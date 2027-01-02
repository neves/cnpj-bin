use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

const DECEMBER_SHA256: &str = "fbfe2c35ca45232795a3c7aea0313c6b690bb3a474eb96fdd31db9ec527fe7dc";
const HEADER: &[u8] = b"CNPJMIX1\x10\x27\0\0\x02\0\0\0\x02\x10\0\0\x03\x10\0\0";

fn main() {
    println!("cargo:rerun-if-env-changed=CNPJ_BITMAP");
    println!("cargo:rerun-if-env-changed=CNPJ_BITMAP_SHA256");
    let path = env::var_os("CNPJ_BITMAP")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../tmp/cnpj.bitmap"))
        .canonicalize()
        .expect("bitmap ausente; defina CNPJ_BITMAP ou consulte o README");
    println!("cargo:rerun-if-changed={}", path.display());
    let data = fs::read(path).expect("não foi possível ler o bitmap");
    let expected = env::var("CNPJ_BITMAP_SHA256").unwrap_or_else(|_| DECEMBER_SHA256.to_owned());
    assert_eq!(
        format!("{:x}", Sha256::digest(&data)),
        expected,
        "SHA-256 do bitmap diferente do esperado"
    );
    assert!(
        data.starts_with(HEADER) && (60_028..=0x100_0000).contains(&data.len()),
        "bitmap incompatível com o leitor CNPJMIX1"
    );
    let mut end = data.len();
    for block in (0..10_000).rev() {
        let entry = 24 + block * 6;
        let id = u16::from_le_bytes(data[entry..entry + 2].try_into().unwrap());
        let info = u32::from_le_bytes(data[entry + 2..entry + 6].try_into().unwrap()) as usize;
        let start = info & 0xff_ffff;
        assert!(
            id as usize == block && info >> 24 < 2 && start + 4 <= end,
            "entrada inválida no índice CNPJMIX1"
        );
        end = start;
    }
    assert_eq!(end, 60_024, "início inválido no índice CNPJMIX1");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("cnpj.bitmap");
    fs::write(output, data).expect("não foi possível embutir o bitmap");
}
