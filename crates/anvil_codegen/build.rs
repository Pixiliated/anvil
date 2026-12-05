// Compiles the C runtime once; the compiler embeds the resulting library and hands it to the linker.
// anvil_core.c holds the objects, which only touch memory; anvil_host.c is the platform beneath them
// in hosted builds, anvil_free.c in freestanding ones (see anvil_platform.h).
fn main() {
    for file in [
        "runtime/anvil_core.c",
        "runtime/anvil_host.c",
        "runtime/anvil_free.c",
        "runtime/anvil_platform.h",
        "runtime/anvil_embed.h",
        "runtime/anvil_hw.h",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
    cc::Build::new()
        .file("runtime/anvil_core.c")
        .file("runtime/anvil_host.c")
        .static_crt(true)
        .opt_level(2)
        .warnings_into_errors(true)
        .cargo_metadata(false)
        .compile("anvil_rt");
    // The freestanding pair is shipped as source, not linked here; compiling it keeps it free of
    // warnings on every build, as the hosted pair is.
    let mut free = cc::Build::new();
    free.file("runtime/anvil_core.c")
        .file("runtime/anvil_free.c")
        .define("ANVIL_FREESTANDING", None)
        .opt_level(2)
        .warnings_into_errors(true)
        .cargo_metadata(false);
    if free.get_compiler().is_like_msvc() {
        free.flag("/GS-").flag("/Zl");
    } else {
        free.flag("-ffreestanding").flag("-fwrapv").flag("-fno-strict-aliasing").flag("-ffp-contract=off");
        free.flag("-fno-stack-protector");
    }
    free.compile("anvil_rt_free");
}
