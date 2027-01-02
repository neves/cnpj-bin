fn main() {
    if std::env::var_os("CARGO_FEATURE_ESTATICO_SEM_PIE").is_some() {
        let flags = std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
        let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
        assert!(
            std::env::var("TARGET").as_deref() == Ok("x86_64-unknown-linux-gnu")
                && features.split(',').any(|feature| feature == "crt-static")
                && flags.split('\u{1f}').any(|flag| matches!(
                    flag,
                    "relocation-model=static" | "-Crelocation-model=static"
                )),
            "estatico-sem-pie requer x86_64 GNU com +crt-static e relocation-model=static"
        );
    }
    if std::env::var_os("CARGO_FEATURE_ENTRADA_NO_STD").is_some()
        && std::env::var("TARGET").unwrap() == "x86_64-unknown-linux-gnu"
    {
        println!("cargo:rustc-link-arg-bin=cnpj=-nostartfiles");
    }
}
