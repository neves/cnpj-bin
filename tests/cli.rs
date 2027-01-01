use parquet::{
    data_type::{ByteArray, ByteArrayType},
    file::writer::SerializedFileWriter,
    schema::parser::parse_message_type,
};
use serde_json::Value;
use std::{
    fs::File,
    path::Path,
    process::{Command, Output},
    sync::Arc,
};
use tempfile::tempdir;

fn write(dir: &Path, table: &str, columns: &[&str], groups: &[&[&[&str]]]) {
    let fields = columns
        .iter()
        .map(|name| format!("REQUIRED BINARY {name} (UTF8);"))
        .collect::<Vec<_>>()
        .join(" ");
    let schema = parse_message_type(&format!("message dados {{ {fields} }}")).unwrap();
    let file = File::create(dir.join(format!("{table}.parquet"))).unwrap();
    let mut writer = SerializedFileWriter::new(file, Arc::new(schema), Default::default()).unwrap();
    for rows in groups {
        let mut group = writer.next_row_group().unwrap();
        for index in 0..columns.len() {
            let mut column = group.next_column().unwrap().unwrap();
            let values = rows
                .iter()
                .map(|row| ByteArray::from(row[index]))
                .collect::<Vec<_>>();
            column
                .typed::<ByteArrayType>()
                .write_batch(&values, None, None)
                .unwrap();
            column.close().unwrap();
        }
        group.close().unwrap();
    }
    writer.close().unwrap();
}

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cnpj"))
        .current_dir(dir)
        .env_remove("CNPJ_DATA_PATH")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn lookup_and_exit_codes() {
    let dir = tempdir().unwrap();
    let data = dir.path().join("tmp/data");
    std::fs::create_dir_all(&data).unwrap();
    let p = data.as_path();
    let root = "01234567";
    let columns = [
        "cnpj_basico",
        "cnpj_ordem",
        "cnpj_dv",
        "cnae_fiscal_principal",
        "motivo_situacao_cadastral",
        "pais",
    ];
    write(
        p,
        "estabelecimentos",
        &columns,
        &[
            &[&["00000000", "0001", "00", "", "", ""]],
            &[
                &[root, "0002", "89", "", "", ""],
                &[root, "0001", "00", "", "", ""],
                &[root, "0001", "89", "001", "00", ""],
            ],
            &[&["99999999", "0001", "00", "", "", ""]],
        ],
    );
    let annex = ["logradouro", "municipio", "cnae_fiscal_secundaria"];
    write(
        p,
        "estabelecimentos-anexo",
        &annex,
        &[
            &[&["Outra", "", ""]],
            &[
                &["Filial", "", ""],
                &["Outra", "", ""],
                &["Praça", "0001", "002,003"],
            ],
            &[&["Outra", "", ""]],
        ],
    );
    write(
        p,
        "empresas",
        &[
            "cnpj_basico",
            "natureza_juridica",
            "qualificacao_responsavel",
        ],
        &[&[&[root, "01", "02"], &["99999999", "02", "00"]]],
    );
    write(
        p,
        "socios",
        &[
            "cnpj_basico",
            "nome_socio",
            "pais",
            "qualificacao_socio",
            "qualificacao_representante_legal",
        ],
        &[&[
            &[root, "Ana", "003", "03", "04"],
            &[root, "João", "", "03", ""],
        ]],
    );
    write(
        p,
        "simples",
        &["cnpj_basico", "opcao_simples"],
        &[&[&[root, "S"]]],
    );
    for (table, codes) in [
        ("cnaes", &["001", "002", "003"][..]),
        ("motivos", &["00"]),
        ("municipios", &["0001"]),
        ("naturezas", &["01"]),
        ("paises", &["003"]),
        ("qualificacoes", &["02", "03", "04"]),
    ] {
        let mut rows = codes
            .iter()
            .map(|code| [*code, "Descrição"])
            .collect::<Vec<_>>();
        rows.push(["999", "Ignorado"]);
        let rows = rows.iter().map(|row| row.as_slice()).collect::<Vec<_>>();
        write(p, table, &["codigo", "descricao"], &[&rows]);
    }

    let output = cli(dir.path(), &["01.234.567/0001-89"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["cnpj"], "01234567000189");
    assert_eq!(result["empresas"].as_array().unwrap().len(), 1);
    assert_eq!(result["estabelecimentos"].as_array().unwrap().len(), 1);
    assert_eq!(
        result["estabelecimentos"][0]["anexo"]["logradouro"],
        "Praça"
    );
    assert_eq!(result["socios"][1]["nome_socio"], "João");
    assert_eq!(result["simples"][0]["opcao_simples"], "S");
    assert_eq!(result["dominios"]["cnaes"].as_array().unwrap().len(), 3);
    assert_eq!(
        result["dominios"]["qualificacoes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(result["dominios"]["paises"][0]["codigo"], "003");

    let configured = Command::new(env!("CARGO_BIN_EXE_cnpj"))
        .env("CNPJ_DATA_PATH", p)
        .arg("01234567000189")
        .output()
        .unwrap();
    assert_eq!(configured.stdout, output.stdout);

    let absent = cli(dir.path(), &["01234567000199"]);
    assert_eq!(absent.status.code(), Some(1));
    assert_eq!(absent.stdout, b"null\n");
    assert_eq!(cli(dir.path(), &["99999999000199"]).status.code(), Some(1));
    for args in [
        &[][..],
        &["123"][..],
        &["0123456700018a"][..],
        &["01.234.567/0001-8a"][..],
    ] {
        let output = cli(dir.path(), args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }

    write(p, "estabelecimentos-anexo", &annex, &[&[&["", "", ""]]]);
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
    write(
        p,
        "estabelecimentos-anexo",
        &annex,
        &[&[&["", "", ""]], &[&["", "", ""]], &[&["", "", ""]]],
    );
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
    std::fs::remove_file(p.join("estabelecimentos-anexo.parquet")).unwrap();
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
}
