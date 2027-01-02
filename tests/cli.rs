#[cfg(feature = "verificar")]
#[test]
fn verifica_cnpj_com_e_sem_dv_correto() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_cnpj-verificar"))
        .args(["00.000.000/0001-91", "00000000000192"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let rows: Vec<serde_json::Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows[0]["status"], "ativo");
    assert_eq!(rows[1]["existe"], false);
}

#[cfg(all(feature = "unificado", feature = "verificar"))]
#[test]
fn unificado_e_separado_retornam_a_mesma_situacao() {
    let run = |path| {
        std::process::Command::new(path)
            .args(["00000000", "00000000000191", "00000000000192"])
            .output()
            .unwrap()
    };
    let unified = run(env!("CARGO_BIN_EXE_cnpj"));
    let verifier = run(env!("CARGO_BIN_EXE_cnpj-verificar"));
    assert!(unified.status.success() && verifier.status.success());
    assert_eq!(unified.stdout, verifier.stdout);
}

#[cfg(feature = "buscar")]
#[test]
fn busca_dados_num_arquivo_binario() {
    use std::io::Write;
    let directory = std::env::temp_dir().join(format!("cnpj-bin-test-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("principal.cnpj");
    let mut data = Vec::new();
    let mut offsets = Vec::new();
    for text in ["00000000", "NOME DE TESTE"] {
        offsets.push(16 + data.len());
        let raw = [&[1, text.len() as u8], text.as_bytes()].concat();
        data.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        data.extend_from_slice(&zstd::bulk::compress(&raw, 1).unwrap());
    }
    offsets.push(16 + data.len());
    let index = serde_json::json!({
        "empresas": [["cnpj_basico", "razao_social"], [["00000000", "00000000", 1, offsets]]]
    });
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(b"CNPJB001").unwrap();
    file.write_all(&((16 + data.len()) as u64).to_le_bytes())
        .unwrap();
    file.write_all(&data).unwrap();
    serde_json::to_writer(file, &index).unwrap();

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_cnpj-buscar"))
        .arg(&path)
        .arg("00000000")
        .output()
        .unwrap();
    #[cfg(feature = "unificado")]
    for name in ["principal.cnpj", "principal-rapido.cnpj"] {
        if name != "principal.cnpj" {
            std::fs::rename(&path, directory.join(name)).unwrap();
        }
        let unified = std::process::Command::new(env!("CARGO_BIN_EXE_cnpj"))
            .current_dir(&directory)
            .args(["dados", "00000000"])
            .output()
            .unwrap();
        assert!(unified.status.success(), "{name}: {:?}", unified.stderr);
        let row: serde_json::Value = serde_json::from_slice(&unified.stdout).unwrap();
        assert_eq!(row["dados"]["empresas"][0]["razao_social"], "NOME DE TESTE");
    }
    std::fs::remove_dir_all(directory).unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        result["dados"]["empresas"][0]["razao_social"],
        "NOME DE TESTE"
    );
}
