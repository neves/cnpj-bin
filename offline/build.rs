use std::{env, fs, path::PathBuf, process::Command};

const SHA256: &str = "fbfe2c35ca45232795a3c7aea0313c6b690bb3a474eb96fdd31db9ec527fe7dc";

fn main() {
    println!("cargo:rerun-if-env-changed=CNPJ_BITMAP");
    let path = env::var_os("CNPJ_BITMAP")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../tmp/cnpj.bitmap"));
    let path = path
        .canonicalize()
        .expect("bitmap ausente; defina CNPJ_BITMAP ou consulte o README");
    println!("cargo:rerun-if-changed={}", path.display());
    let hash = Command::new("sha256sum")
        .arg(&path)
        .output()
        .expect("sha256sum indisponível");
    assert!(
        hash.status.success() && hash.stdout.starts_with(SHA256.as_bytes()),
        "bitmap diferente da competência 2026-12"
    );
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("cnpj.bitmap");
    fs::copy(path, output).expect("não foi possível embutir o bitmap");
}
