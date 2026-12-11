//! Build script: compile shaders/*.wgsl → OUT_DIR/*.spv at build time using
//! naga (pure-Rust WGSL→SPIR-V, no external binary toolchain).
//! Satisfies the "0 binaries in repo" constraint: only .wgsl text is committed.

fn main() {
    compile_shader("shaders/quad.wgsl", "quad.spv");
    compile_shader("shaders/path.wgsl", "path.spv");
    compile_shader("shaders/shadow.wgsl", "shadow.spv");
    compile_shader("shaders/present.wgsl", "present.spv");
    compile_shader("shaders/textured.wgsl", "textured.spv");
    compile_shader("shaders/polychrome.wgsl", "polychrome.spv");
}

fn compile_shader(src_rel: &str, out_name: &str) {
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
    let src_path = std::path::Path::new(src_rel);
    println!("cargo:rerun-if-changed={}", src_path.display());

    let src = std::fs::read_to_string(src_path)
        .unwrap_or_else(|e| panic!("read {src_rel}: {e}"));

    // Parse WGSL → naga Module.
    let module = naga::front::wgsl::parse_str(&src).unwrap_or_else(|errors| {
        panic!("WGSL parse errors in {src_rel}:\n{errors:?}");
    });

    // Validate the module (SPIR-V backend requires a validated module).
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    let module_info = validator
        .validate(&module)
        .unwrap_or_else(|e| panic!("naga validation failed for {src_rel}: {e:?}"));

    // Write SPIR-V. pipeline_options = None writes ALL entry points
    // (both @vertex "vs" and @fragment "fs") into one .spv binary.
    let options = naga::back::spv::Options::default();
    let spv_words: Vec<u32> = naga::back::spv::write_vec(
        &module,
        &module_info,
        &options,
        None,
    )
    .unwrap_or_else(|e| panic!("SPIR-V write failed for {src_rel}: {e:?}"));

    // SPIR-V is a Vec<u32>; serialize as little-endian bytes to .spv.
    let bytes: Vec<u8> = spv_words
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    let out_path = std::path::Path::new(&out_dir).join(out_name);
    std::fs::write(&out_path, &bytes)
        .unwrap_or_else(|e| panic!("write {out_name} to OUT_DIR: {e}"));
    println!(
        "cargo:warning=compiled {src_rel} → {} ({} bytes)",
        out_path.display(),
        bytes.len()
    );
}
