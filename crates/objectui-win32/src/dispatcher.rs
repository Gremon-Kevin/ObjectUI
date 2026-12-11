//! Dispatcher bridging GPUI tasks onto the calloop event loop.
//!
//! `dispatch`/`dispatch_on_main_thread` send the `RunnableVariant` (wrapped
//! in `Option` so the `calloop::channel::Event::Msg` callback can `.take()` it
//! out of `&mut Event`) over a `calloop::channel`; the receiver is a `Channel`
//! source registered in `Win32Platform::run` whose callback runs the task on
//! the main thread. This replaces the previous `PostMessageW(WM_DISPATCH)`
//! dual-wake scheme (§3.6 single-host): the only wake mechanism is now the
//! calloop loop itself, woken by the channel source when a task is sent.
//!
//! NOTE on `dispatch_after`: the §3.6 / §4.2 ideal was a one-shot
//! `calloop::timer::Timer` source per scheduled task. That requires storing a
//! `calloop::LoopHandle<'a, ()>` in this dispatcher, but `LoopHandle` carries
//! a lifetime tied to the `EventLoop` (created in `run`, dropped when `run`
//! returns) — incompatible with the `'static` `Arc<Win32Dispatcher>` that
//! `BackgroundExecutor`/`ForegroundExecutor` hold. Rather than propagating a
//! lifetime parameter through the whole platform/dispatcher/executor graph,
//! scheduled tasks are kept in a `Mutex<Vec<(Instant, RunnableVariant)>>`
//! drained by the per-tick callback in `run` (~60fps). The single-host
//! invariant is preserved: all task execution happens on the calloop loop,
//! there is still no independent `PostMessageW` wake path.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use calloop::channel::Sender;
use objectui_core as gpui;
use gpui::{PlatformDispatcher, Priority, RunnableVariant};

pub struct Win32Dispatcher {
    main_thread_id: u32,
    sender: Mutex<Option<Sender<Option<RunnableVariant>>>>,
    scheduled: Mutex<Vec<(Instant, RunnableVariant)>>,
}

impl Win32Dispatcher {
    pub fn new(main_thread_id: u32) -> Self {
        Self {
            main_thread_id,
            sender: Mutex::new(None),
            scheduled: Mutex::new(Vec::new()),
        }
    }

    /// Called by the platform once the calloop `EventLoop` is created, so
    /// `dispatch`/`dispatch_on_main_thread` can send runnables through it.
    pub fn set_sender(&self, sender: Sender<Option<RunnableVariant>>) {
        *self.sender.lock().unwrap() = Some(sender);
    }

    /// Drain immediately-due scheduled tasks. Called by the run loop's
    /// per-tick callback (~60fps when idle).
    pub fn drain_scheduled(&self) -> Vec<RunnableVariant> {
        let now = Instant::now();
        let mut due = Vec::new();
        let mut remaining = Vec::new();
        for (when, r) in self.scheduled.lock().unwrap().drain(..) {
            if when <= now {
                due.push(r);
            } else {
                remaining.push((when, r));
            }
        }
        *self.scheduled.lock().unwrap() = remaining;
        due
    }
}

impl PlatformDispatcher for Win32Dispatcher {
    fn is_main_thread(&self) -> bool {
        unsafe { windows::Win32::System::Threading::GetCurrentThreadId() == self.main_thread_id }
    }

    fn dispatch(&self, runnable: RunnableVariant, _priority: Priority) {
        // Sending wakes the calloop loop via the `Channel` source; the
        // source's callback runs the task on the main thread. If the channel
        // is closed (loop exited), the runnable is dropped — same semantics as
        // the old queue.
        if let Some(sender) = self.sender.lock().unwrap().as_ref() {
            let _ = sender.send(Some(runnable));
        }
    }

    fn dispatch_on_main_thread(&self, runnable: RunnableVariant, priority: Priority) {
        self.dispatch(runnable, priority);
    }

    fn dispatch_after(&self, duration: Duration, runnable: RunnableVariant) {
        let due = Instant::now() + duration;
        self.scheduled.lock().unwrap().push((due, runnable));
    }

    fn spawn_realtime(&self, f: Box<dyn FnOnce() + Send>) {
        std::thread::spawn(f);
    }
}
