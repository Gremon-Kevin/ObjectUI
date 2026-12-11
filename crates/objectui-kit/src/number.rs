//! 数值工具：step 累加对齐 + 短格式化——消除浮点累加噪声。
//!
//! `0.5 + 0.1` 连续按 step 按钮，f32 二进制表示会累积出
//! `0.7000000000000001` 这类长小数；显示层若直接 `format!("{}", v)` 会越来
//! 越长。这里提供两个修复：
//! - [`snap_step`]：加减后按 step 的精度取整，**源头**消除噪声；
//! - [`format_short_float`]：显示前 round + trim 尾 0，**显示层**兜底。

/// step 加减后按 step 精度取整，消除二进制浮点累加噪声。
///
/// `step=0.1` → 精度 1 位小数；`step=0.25` → 2 位；`step=1.0` → 0 位
/// （整数 step 不 round——value 本身可能带小数，如 2.5+1=3.5 应保留）。
pub fn snap_step(value: f32, step: f32) -> f32 {
    let decimals = step_decimals(step);
    if decimals == 0 {
        return value;
    }
    let mult = 10f64.powi(decimals as i32);
    (((value as f64) * mult).round() / mult) as f32
}

/// step 的小数位数（最多 6 位）。整数 step → 0。
///
/// 不能用 `ceil(-log10(step))`：`0.1_f32` 实际是 `0.10000000149011612`，
/// log10 得 `-0.99999999`，ceil 后为 0 → mult=1 → snap 退化为 round 到整数
/// （`round(0.79999995)=1.0`）。循环乘 10 检测误差更可靠。
fn step_decimals(step: f32) -> u32 {
    let mut d = step as f64;
    if d == d.trunc() {
        return 0;
    }
    let mut n = 0;
    while n < 6 {
        d *= 10.0;
        n += 1;
        if (d - d.round()).abs() < 1e-6 {
            break;
        }
    }
    n
}

/// 短格式化：round 到 6 位小数消除二进制噪声 + trim 尾 0 + 整数去小数点。
/// `0.7000000000000001 → "0.7"`、`3.0 → "3"`、`0.33333334 → "0.333333"`。
pub fn format_short_float(v: f32) -> String {
    let v = v as f64;
    if !v.is_finite() {
        return format!("{v}");
    }
    let r = (v * 1e6).round() / 1e6;
    if r == r.trunc() {
        return format!("{}", r as i64);
    }
    let mut s = format!("{r}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_step_cleans_float_noise() {
        // 0.5 连按 3 次 +0.1：0.6 → 0.7000000000000001 → 0.8000000000000001
        let mut v = 0.5_f32;
        for _ in 0..3 {
            v = snap_step(v + 0.1, 0.1);
        }
        assert_eq!(v, 0.8);
        // 整数 step：不进小数位
        assert_eq!(snap_step(2.0 + 1.0, 1.0), 3.0);
        // 0.25 步进（2 位小数）
        assert_eq!(snap_step(0.5 + 0.25, 0.25), 0.75);
    }

    #[test]
    fn format_short_float_trims_noise() {
        assert_eq!(format_short_float(0.7000000000000001), "0.7");
        assert_eq!(format_short_float(3.0), "3");
        assert_eq!(format_short_float(-0.5), "-0.5");
        assert_eq!(format_short_float(0.65), "0.65");
        // 真小数保留（1/3 的 f32 近似）
        assert_eq!(format_short_float(1.0 / 3.0), "0.333333");
    }
}

