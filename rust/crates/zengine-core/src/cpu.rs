//! The CPU features the build relies on: x86-64 builds target `x86-64-v3` (rust/.cargo/config.toml). Code compiled
//! for features the CPU lacks stops with an illegal instruction, so the executables check first.

/// Features this build was compiled to use that the running CPU lacks: empty when it has them all (and on other
/// architectures, or in a build without them).
pub fn missing_features() -> Vec<&'static str> {
    #[allow(unused_mut)]
    let mut missing = Vec::new();
    #[cfg(target_arch = "x86_64")]
    {
        macro_rules! check {
            ($($f:tt),*) => {$(
                if cfg!(target_feature = $f) && !std::arch::is_x86_feature_detected!($f) {
                    missing.push($f);
                }
            )*};
        }
        check!("avx", "avx2", "bmi1", "bmi2", "f16c", "fma", "lzcnt", "movbe");
    }
    missing
}

/// Why this CPU cannot run the build, or `None` when it can.
pub fn unsupported_message() -> Option<String> {
    let missing = missing_features();
    (!missing.is_empty()).then(|| {
        format!(
            "ZEngine needs a processor with AVX2 (Intel 2013 or newer, AMD 2015 or newer). This one lacks: {}.",
            missing.join(", ")
        )
    })
}

/// Exits with the reason on stderr when the CPU cannot run the build. Call first thing in `main`.
pub fn require_supported() {
    if let Some(m) = unsupported_message() {
        eprintln!("{m}");
        std::process::exit(1);
    }
}
