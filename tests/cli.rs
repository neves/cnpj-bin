use parquet::{
    data_type::{ByteArray, ByteArrayType, Int32Type},
    file::metadata::ParquetMetaDataWriter,
    file::properties::{EnabledStatistics, WriterProperties},
    file::reader::{FileReader, SerializedFileReader},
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
        .map(|name| match *name {
            "correio_eletronico" | "raiz_opcional" => format!("OPTIONAL BINARY {name} (UTF8);"),
            "binario" => "REQUIRED BINARY binario;".into(),
            "coluna_invalida" => "REQUIRED INT32 coluna_invalida;".into(),
            _ => format!("REQUIRED BINARY {name} (UTF8);"),
        })
        .collect::<Vec<_>>()
        .join(" ");
    let schema = parse_message_type(&format!("message dados {{ {fields} }}")).unwrap();
    let file = File::create(dir.join(format!("{table}.parquet"))).unwrap();
    let mut props = WriterProperties::builder();
    if table == "estabelecimentos" || columns == ["coluna_invalida"] || columns == ["raiz_opcional"]
    {
        props = props.set_statistics_enabled(EnabledStatistics::None);
    }
    let mut writer =
        SerializedFileWriter::new(file, Arc::new(schema), Arc::new(props.build())).unwrap();
    for rows in groups {
        let mut group = writer.next_row_group().unwrap();
        for (index, name) in columns.iter().enumerate() {
            let mut column = group.next_column().unwrap().unwrap();
            match *name {
                "coluna_invalida" => {
                    column
                        .typed::<Int32Type>()
                        .write_batch(&vec![0; rows.len()], None, None)
                        .unwrap();
                }
                "binario" => {
                    column
                        .typed::<ByteArrayType>()
                        .write_batch(&vec![ByteArray::from(vec![255]); rows.len()], None, None)
                        .unwrap();
                }
                "correio_eletronico" | "raiz_opcional" => {
                    let levels: Vec<_> = rows
                        .iter()
                        .map(|row| i16::from(!row[index].is_empty()))
                        .collect();
                    let values: Vec<_> = rows
                        .iter()
                        .filter(|row| !row[index].is_empty())
                        .map(|row| ByteArray::from(row[index]))
                        .collect();
                    column
                        .typed::<ByteArrayType>()
                        .write_batch(&values, Some(&levels), None)
                        .unwrap();
                }
                _ => {
                    let values: Vec<_> =
                        rows.iter().map(|row| ByteArray::from(row[index])).collect();
                    column
                        .typed::<ByteArrayType>()
                        .write_batch(&values, None, None)
                        .unwrap();
                }
            }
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
        .env_remove("CNPJ_PROFILE")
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
        "ddd_1",
        "telefone_1",
        "numero",
    ];
    write(
        p,
        "estabelecimentos",
        &columns,
        &[
            &[&["00000000", "0001", "00", "", "", "", "", "", ""]],
            &[
                &[root, "0002", "89", "", "", "", "", "", ""],
                &[root, "0001", "00", "", "", "", "", "", ""],
                &[
                    root,
                    "0001",
                    "89",
                    "001",
                    "00",
                    "",
                    " 01 ",
                    "012345678",
                    " 42 ",
                ],
            ],
            &[&["99999999", "0001", "00", "", "", "", "", "", ""]],
        ],
    );
    let annex = [
        "logradouro",
        "municipio",
        "cnae_fiscal_secundaria",
        "correio_eletronico",
    ];
    write(
        p,
        "estabelecimentos-anexo",
        &annex,
        &[
            &[&["Outra", "", "", ""]],
            &[
                &["Filial", "", "", ""],
                &["Outra", "", "", ""],
                &[" Praça ", "0001", "002,003", " TESTE@EXEMPLO.COM "],
            ],
            &[&["Outra", "", "", ""]],
        ],
    );
    let mut companies: Vec<&[&str]> = vec![&["00000001", "02", "00", "1,00"]; 8191];
    let matching_company = [root, "01", "02", "1200,50"];
    companies.extend([matching_company.as_slice(); 2]);
    write(
        p,
        "empresas",
        &[
            "cnpj_basico",
            "natureza_juridica",
            "qualificacao_responsavel",
            "capital_social",
        ],
        &[
            &[&["00000000", "02", "00", "1,00"]],
            &companies,
            &[&["99999999", "02", "00", "1,00"]],
        ],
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
        &[
            &[&["00000000", "Outra pessoa", "", "", ""]],
            &[
                &[root, "Ana", "003", "03", "04"],
                &[root, "João", "", "03", ""],
            ],
        ],
    );
    write(
        p,
        "simples",
        &[
            "cnpj_basico",
            "opcao_simples",
            "opcao_mei",
            "data_opcao_mei",
            "data_opcao_simples",
        ],
        &[&[&[root, " S ", "N", " 00000000 ", " 20260101 "]]],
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
    assert_eq!(result["cnpj"], "01.234.567/0001-89");
    assert_eq!(result["empresas"].as_array().unwrap().len(), 2);
    assert_eq!(result["estabelecimentos"].as_array().unwrap().len(), 1);
    assert_eq!(
        result["estabelecimentos"][0]["endereco"]["logradouro"],
        "Praça"
    );
    assert_eq!(result["socios"][1]["nome_socio"], "João");
    assert_eq!(result["simples"][0]["opcao_simples"], true);
    assert_eq!(result["dominios"]["cnaes"].as_array().unwrap().len(), 3);
    assert_eq!(
        result["dominios"]["qualificacoes"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(result["dominios"]["paises"][0]["codigo"], 3);

    let establishment = &result["estabelecimentos"][0];
    assert_eq!(establishment["endereco"].get("pais"), Some(&Value::Null));
    assert_eq!(
        establishment["atividade_economica"]["cnae_fiscal_principal"],
        1
    );
    assert_eq!(establishment["situacao"]["motivo_situacao_cadastral"], 0);
    assert_eq!(establishment["cnpj"], "01.234.567/0001-89");
    assert_eq!(
        establishment["contato"]["correio_eletronico"],
        "teste@exemplo.com"
    );
    assert_eq!(
        establishment["contato"]["telefone_1"],
        serde_json::json!({"ddd": 1, "numero": "012345678"})
    );
    assert_eq!(establishment["endereco"]["numero"], 42);
    assert_eq!(result["simples"][0]["opcao_mei"], false);
    assert_eq!(
        result["simples"][0].get("data_opcao_mei"),
        Some(&Value::Null)
    );
    assert_eq!(result["simples"][0]["data_opcao_simples"], "2026-01-01");
    assert_eq!(result["empresas"][0]["capital_social"], 1200.50);
    assert!(establishment.get("cadastro").is_none());
    assert!(establishment.get("anexo").is_none());
    assert_eq!(result["socios"][1].get("pais"), Some(&Value::Null));
    for (input, digits, count) in [
        ("01234567", "01.234.567", 3),
        ("01.234.567", "01.234.567", 3),
        ("012345670001", "01.234.567", 2),
        ("01.234.567/0001", "01.234.567", 2),
    ] {
        let output = cli(dir.path(), &[input]);
        assert!(
            output.status.success(),
            "{input}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["cnpj"], digits);
        assert_eq!(result["estabelecimentos"].as_array().unwrap().len(), count);
    }
    assert_eq!(cli(dir.path(), &["01.234.567/00-1"]).status.code(), Some(2));

    let profiled = Command::new(env!("CARGO_BIN_EXE_cnpj"))
        .env("CNPJ_DATA_PATH", p)
        .env("CNPJ_PROFILE", "1")
        .arg("01234567000189")
        .output()
        .unwrap();
    assert!(profiled.status.success());
    let profiled_json: Value = serde_json::from_slice(&profiled.stdout).unwrap();
    assert_eq!(profiled_json["cnpj"], result["cnpj"]);
    assert!(output.stderr.is_empty());
    let profile: Value = serde_json::from_slice(&profiled.stderr).unwrap();
    let events = profile["perfil_cnpj"].as_array().unwrap();
    for stage in [
        "abrir_parquet",
        "localizar_grupo",
        "buscar_raiz",
        "decodificar_linhas",
        "ler_e_juntar_anexo",
        "ler_dominio",
        "montar_resultado",
        "consulta",
        "renderizar_json",
        "escrever_stdout",
    ] {
        assert!(
            events.iter().any(|event| event["etapa"] == stage
                && event["inicio_ms"].as_f64().unwrap() >= 0.0
                && event["duracao_ms"].as_f64().unwrap() >= 0.0),
            "{stage}"
        );
    }

    let configured = Command::new(env!("CARGO_BIN_EXE_cnpj"))
        .env("CNPJ_DATA_PATH", p)
        .arg("01234567000189")
        .output()
        .unwrap();
    let mut configured: Value = serde_json::from_slice(&configured.stdout).unwrap();
    let mut result = result;
    for json in [&mut configured, &mut result] {
        let elapsed = json.as_object_mut().unwrap().remove("elapsed").unwrap();
        assert!(elapsed.is_u64());
    }
    assert_eq!(configured, result);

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

    for table in ["empresas", "socios", "simples", "cnaes", "estabelecimentos"] {
        let path = p.join(format!("{table}.parquet"));
        let original = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
        std::fs::write(path, original).unwrap();
    }
    let corrupt_column = |table: &str, group: usize, column: usize| {
        let path = p.join(format!("{table}.parquet"));
        let mut bytes = std::fs::read(&path).unwrap();
        let original = bytes.clone();
        let reader = SerializedFileReader::new(File::open(&path).unwrap()).unwrap();
        let (offset, length) = reader
            .metadata()
            .row_group(group)
            .column(column)
            .byte_range();
        bytes[offset as usize..(offset + length) as usize].fill(255);
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
        std::fs::write(path, original).unwrap();
    };
    corrupt_column("estabelecimentos", 1, 0);
    corrupt_column("estabelecimentos", 1, 1);
    corrupt_column("estabelecimentos-anexo", 1, 0);
    corrupt_column("cnaes", 0, 0);
    corrupt_column("empresas", 1, 0);
    let companies_path = p.join("empresas.parquet");
    let companies_original = std::fs::read(&companies_path).unwrap();
    for col in ["coluna_invalida", "raiz_opcional"] {
        write(p, "empresas", &[col], &[&[&[""]]]);
        assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
    }
    write(p, "empresas", &[], &[]);
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
    std::fs::write(&companies_path, "Parquet inválido").unwrap();
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
    std::fs::write(companies_path, companies_original).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let invalid = Command::new(env!("CARGO_BIN_EXE_cnpj"))
            .arg(std::ffi::OsStr::from_bytes(&[255]))
            .output()
            .unwrap();
        assert_eq!(invalid.status.code(), Some(2));
    }
    // Um anexo com rodapé alinhado, mas dados truncados no grupo central.
    write(
        p,
        "estabelecimentos-anexo",
        &annex,
        &[
            &[&["", "", "", ""]],
            &[&["", "", "", ""]],
            &[&["", "", "", ""]],
        ],
    );
    let annex_path = p.join("estabelecimentos-anexo.parquet");
    let reader = SerializedFileReader::new(File::open(&annex_path).unwrap()).unwrap();
    let mut groups = reader.metadata().row_groups().to_vec();
    groups[1] = groups[1]
        .clone()
        .into_builder()
        .set_num_rows(3)
        .build()
        .unwrap();
    let metadata = reader
        .metadata()
        .clone()
        .into_builder()
        .set_row_groups(groups)
        .build();
    ParquetMetaDataWriter::new(
        File::options().append(true).open(&annex_path).unwrap(),
        &metadata,
    )
    .finish()
    .unwrap();
    for cnpj in ["01234567000100", "01234567000189"] {
        let output = cli(dir.path(), &[cnpj]);
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("linha Parquet ausente"));
    }
    write(p, "estabelecimentos-anexo", &annex, &[&[&["", "", "", ""]]]);
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
    write(
        p,
        "estabelecimentos-anexo",
        &annex,
        &[
            &[&["", "", "", ""]],
            &[&["", "", "", ""]],
            &[&["", "", "", ""]],
        ],
    );
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
    write(
        p,
        "estabelecimentos-anexo",
        &["coluna_invalida"],
        &[&[&[""]], &[&[""], &[""], &[""]], &[&[""]]],
    );
    let invalid = cli(dir.path(), &["01234567000189"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("coluna Parquet não textual"));
    write(
        p,
        "estabelecimentos-anexo",
        &["binario"],
        &[&[&[""]], &[&[""], &[""], &[""]], &[&[""]]],
    );
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
    assert_eq!(cli(dir.path(), &["50000000"]).status.code(), Some(1));
    std::fs::remove_file(p.join("estabelecimentos-anexo.parquet")).unwrap();
    assert_eq!(cli(dir.path(), &["01234567000189"]).status.code(), Some(2));
}
