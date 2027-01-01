use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};
use parquet::{
    column::reader::ColumnReader,
    data_type::ByteArray,
    record::{Field, Row},
};
use serde_json::{Map, Value, json};
use std::{
    env,
    error::Error,
    ffi::OsString,
    fs::File,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Mutex,
    thread,
    time::Instant,
};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
type Parquet = SerializedFileReader<File>;
type LocatedRow = (usize, usize, Map<String, Value>);

struct Profile {
    origin: Instant,
    events: Option<Mutex<Vec<Value>>>,
}

struct Span<'a> {
    profile: &'a Profile,
    stage: &'static str,
    table: Option<&'a str>,
    start: Instant,
}

impl Profile {
    fn span<'a>(&'a self, stage: &'static str, table: Option<&'a str>) -> Option<Span<'a>> {
        self.events.as_ref().map(|_| Span {
            profile: self,
            stage,
            table,
            start: Instant::now(),
        })
    }
}

impl Drop for Span<'_> {
    fn drop(&mut self) {
        let end = Instant::now();
        let elapsed = end.duration_since(self.start).as_secs_f64() * 1000.0;
        let offset = self.start.duration_since(self.profile.origin).as_secs_f64() * 1000.0;
        let events = self.profile.events.as_ref().expect("perfil habilitado");
        events.lock().expect("perfil indisponível").push(json!({
            "etapa": self.stage, "tabela": self.table, "inicio_ms": offset, "duracao_ms": elapsed,
        }));
    }
}

fn row_json(row: &Row) -> Map<String, Value> {
    row.get_column_iter()
        .map(|(name, field)| {
            let value = match field {
                Field::Str(text)
                    if text.trim().is_empty()
                        || (name.starts_with("data_") && text.trim() == "00000000") =>
                {
                    Value::Null
                }
                Field::Str(text)
                    if name.starts_with("data_")
                        && text.trim().len() == 8
                        && text.trim().bytes().all(|byte| byte.is_ascii_digit()) =>
                {
                    let date = text.trim();
                    Value::String(format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]))
                }
                Field::Str(text) if text.trim() != text => Value::String(text.trim().into()),
                _ => field.to_json_value(),
            };
            (name.clone(), value)
        })
        .collect()
}

fn format_root(root: &str) -> String {
    format!("{}.{}.{}", &root[..2], &root[2..5], &root[5..])
}

fn normalize_values(scope: &str, value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (field, value) in fields {
                let field =
                    if field == "numero" && matches!(scope, "telefone_1" | "telefone_2" | "fax") {
                        scope
                    } else {
                        field
                    };
                normalize_values(field, value);
            }
        }
        Value::Array(values) => {
            for value in values {
                normalize_values(scope, value);
            }
        }
        Value::String(text) => {
            let converted = match (scope, text.as_str()) {
                ("opcao_simples" | "opcao_mei", "S") => Some(Value::Bool(true)),
                ("opcao_simples" | "opcao_mei", "N") => Some(Value::Bool(false)),
                ("correio_eletronico", email) => Some(Value::String(email.to_lowercase())),
                ("capital_social", amount) => amount
                    .replace(',', ".")
                    .parse::<f64>()
                    .ok()
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number),
                (
                    "codigo"
                    | "natureza_juridica"
                    | "qualificacao_responsavel"
                    | "porte_empresa"
                    | "identificador_matriz_filial"
                    | "situacao_cadastral"
                    | "motivo_situacao_cadastral"
                    | "pais"
                    | "municipio"
                    | "cnae_fiscal_principal"
                    | "identificador_socio"
                    | "qualificacao_socio"
                    | "qualificacao_representante_legal"
                    | "faixa_etaria"
                    | "numero"
                    | "ddd",
                    number,
                ) => number.parse::<i64>().ok().map(|number| json!(number)),
                _ => None,
            };
            if let Some(converted) = converted {
                *value = converted;
            }
        }
        _ => {}
    }
}

fn group_establishment(mut row: Map<String, Value>, annex: Map<String, Value>) -> Value {
    row.extend(annex);
    let root = format_root(
        row["cnpj_basico"]
            .as_str()
            .expect("raiz do estabelecimento"),
    );
    let order = row["cnpj_ordem"]
        .as_str()
        .expect("ordem do estabelecimento");
    let dv = row["cnpj_dv"].as_str().expect("DV do estabelecimento");
    row.insert("cnpj".into(), json!(format!("{root}/{order}-{dv}")));

    let mut contact = Map::new();
    for (number, ddd) in [
        ("telefone_1", "ddd_1"),
        ("telefone_2", "ddd_2"),
        ("fax", "ddd_fax"),
    ] {
        let ddd = row.remove(ddd).unwrap_or(Value::Null);
        let value = row.remove(number).unwrap_or(Value::Null);
        contact.insert(number.into(), json!({"ddd": ddd, "numero": value}));
    }
    contact.insert(
        "correio_eletronico".into(),
        row.remove("correio_eletronico").unwrap_or(Value::Null),
    );
    row.insert("contato".into(), Value::Object(contact));
    for (group, fields) in [
        (
            "endereco",
            &[
                "tipo_logradouro",
                "logradouro",
                "numero",
                "complemento",
                "bairro",
                "cep",
                "uf",
                "municipio",
                "pais",
                "nome_cidade_exterior",
            ][..],
        ),
        (
            "atividade_economica",
            &[
                "data_inicio_atividade",
                "cnae_fiscal_principal",
                "cnae_fiscal_secundaria",
            ],
        ),
        (
            "situacao",
            &[
                "situacao_cadastral",
                "data_situacao_cadastral",
                "motivo_situacao_cadastral",
                "situacao_especial",
                "data_situacao_especial",
            ],
        ),
    ] {
        let values = fields
            .iter()
            .filter_map(|&field| row.remove_entry(field))
            .collect();
        row.insert(group.into(), Value::Object(values));
    }
    Value::Object(row)
}

fn open(dir: &Path, table: &str, profile: &Profile) -> Result<Parquet> {
    let _span = profile.span("abrir_parquet", Some(table));
    let path = dir.join(format!("{table}.parquet"));
    let file = File::open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    SerializedFileReader::new(file).map_err(Into::into)
}

fn normalize(input: &str) -> Result<String> {
    let digits = match input.as_bytes() {
        [_, _, b'.', _, _, _, b'.', _, _, _]
        | [_, _, b'.', _, _, _, b'.', _, _, _, b'/', _, _, _, _]
        | [
            _,
            _,
            b'.',
            _,
            _,
            _,
            b'.',
            _,
            _,
            _,
            b'/',
            _,
            _,
            _,
            _,
            b'-',
            _,
            _,
        ] => {
            let digits = input.replace(['.', '/', '-'], "");
            if digits.len()
                != input.len()
                    - match input.len() {
                        10 => 2,
                        15 => 3,
                        _ => 4,
                    }
            {
                return Err("pontuação inválida no CNPJ".into());
            }
            digits
        }
        _ => input.to_owned(),
    };
    if !matches!(digits.len(), 8 | 12 | 14) || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("informe 8, 12 ou 14 dígitos do CNPJ, com ou sem pontuação".into());
    }
    Ok(digits)
}

fn text_column(
    group: &dyn RowGroupReader,
    index: usize,
) -> Result<parquet::column::reader::ColumnReaderImpl<parquet::data_type::ByteArrayType>> {
    group
        .get_column_reader(index)
        .map_err(Into::into)
        .and_then(|reader| match reader {
            ColumnReader::ByteArrayColumnReader(reader) => Ok(reader),
            _ => Err("coluna Parquet não textual".into()),
        })
}

// As tabelas de consulta são colunas UTF-8 planas, obrigatórias ou opcionais.
fn selected_rows(
    group: &dyn RowGroupReader,
    indices: &mut dyn Iterator<Item = usize>,
) -> Result<Vec<Map<String, Value>>> {
    let mut rows: Vec<_> = indices.map(|index| (index, Vec::new())).collect();
    for (index, column) in group.metadata().schema_descr().columns().iter().enumerate() {
        let mut reader = text_column(group, index)?;
        let mut next = 0;
        let mut levels = Vec::new();
        let mut values = Vec::new();
        for (index, row) in &mut rows {
            let index = *index;
            let skip = index - next;
            (reader.skip_records(skip)? == skip)
                .then_some(())
                .ok_or("linha Parquet ausente")?;
            levels.clear();
            values.clear();
            let (count, _, _) = reader.read_records(1, Some(&mut levels), None, &mut values)?;
            (count == 1).then_some(()).ok_or("linha Parquet ausente")?;
            let field = match values.first() {
                Some(value) => Field::Str(value.as_utf8()?.into()),
                None => Field::Null,
            };
            row.push((column.name().to_owned(), field));
            next = index + 1;
        }
    }
    Ok(rows
        .into_iter()
        .map(|(_, fields)| row_json(&Row::new(fields)))
        .collect())
}

fn read_roots(
    group: &dyn RowGroupReader,
    count: usize,
    consume: &mut dyn FnMut(&[ByteArray]) -> bool,
) -> Result<()> {
    let mut reader = text_column(group, 0)?;
    let mut keys = Vec::new();
    let mut levels = Vec::new();
    for offset in (0..count).step_by(8192) {
        keys.clear();
        levels.clear();
        let size = (count - offset).min(8192);
        reader.read_records(size, Some(&mut levels), None, &mut keys)?;
        (keys.len() == size)
            .then_some(())
            .ok_or("grupo de linhas sem raiz de CNPJ")?;
        if !consume(&keys) {
            break;
        }
    }
    Ok(())
}

fn root_rows(group: &dyn RowGroupReader, root: &[u8]) -> Result<std::ops::Range<usize>> {
    let mut offset = 0;
    let mut range = 0..0;
    // Reaproveita o lote e para assim que a ordenação ultrapassa a raiz.
    read_roots(group, group.metadata().num_rows() as usize, &mut |keys| {
        let start = keys.partition_point(|key| key.data() < root);
        let end = start + keys[start..].partition_point(|key| key.data() == root);
        if range.is_empty() {
            range.start = offset + start;
        }
        range.end = offset + end;
        offset += keys.len();
        end == keys.len()
    })
    .map(|()| range)
}

fn matching(
    reader: &Parquet,
    root: &str,
    table: &str,
    profile: &Profile,
) -> Result<Vec<LocatedRow>> {
    let groups = profile.span("localizar_grupo", Some(table));
    if reader
        .metadata()
        .file_metadata()
        .schema_descr()
        .num_columns()
        == 0
    {
        return Err("schema sem colunas".into());
    }
    let mut lo = 0;
    let mut hi = reader.num_row_groups();
    // A fonte ordena as linhas pela raiz. O grupo anterior à primeira
    // raiz maior ou igual pode conter o início das correspondências.
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if let Some(min) = reader
            .metadata()
            .row_group(mid)
            .column(0)
            .statistics()
            .filter(|stats| stats.min_is_exact())
            .and_then(|stats| stats.min_bytes_opt())
        {
            if min < root.as_bytes() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
            continue;
        }
        let group = reader
            .get_row_group(mid)
            .expect("grupo válido; filtros Bloom desabilitados");
        let mut precedes = false;
        read_roots(group.as_ref(), 1, &mut |keys| {
            precedes = keys[0].data() < root.as_bytes();
            false
        })?;
        if precedes {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }

    drop(groups);
    let mut matches = Vec::new();
    for group in lo.saturating_sub(1)..reader.num_row_groups() {
        if let Some(stats) = reader.metadata().row_group(group).column(0).statistics() {
            if stats.min_is_exact()
                && stats
                    .min_bytes_opt()
                    .is_some_and(|min| min > root.as_bytes())
            {
                break;
            }
            if stats.max_is_exact()
                && stats
                    .max_bytes_opt()
                    .is_some_and(|max| max < root.as_bytes())
            {
                continue;
            }
        }
        let row_group = reader
            .get_row_group(group)
            .expect("grupo válido; filtros Bloom desabilitados");
        let indices = {
            let _span = profile.span("buscar_raiz", Some(table));
            root_rows(row_group.as_ref(), root.as_bytes())?
        };
        if !indices.is_empty() {
            let _span = profile.span("decodificar_linhas", Some(table));
            let rows = selected_rows(row_group.as_ref(), &mut indices.clone())?;
            matches.extend(
                indices
                    .clone()
                    .zip(rows)
                    .map(|(index, row)| (group, index, row)),
            );
        }
        if indices.end < row_group.metadata().num_rows() as usize {
            break;
        }
    }
    Ok(matches)
}

fn company_rows(dir: &Path, table: &str, root: &str, profile: &Profile) -> Result<Vec<Value>> {
    Ok(matching(&open(dir, table, profile)?, root, table, profile)?
        .into_iter()
        .map(|(_, _, row)| Value::Object(row))
        .collect())
}

fn load_branches(
    dir: &Path,
    establishments: &Parquet,
    mut matches: std::iter::Peekable<impl Iterator<Item = LocatedRow>>,
    profile: &Profile,
) -> Result<Vec<Value>> {
    let annex = open(dir, "estabelecimentos-anexo", profile)?;
    let _span = profile.span("ler_e_juntar_anexo", Some("estabelecimentos-anexo"));
    if establishments.metadata().num_row_groups() != annex.metadata().num_row_groups() {
        return Err("cadastro e anexo têm quantidades diferentes de grupos de linhas".into());
    }
    let mut branches = Vec::new();
    while let Some(&(group, _, _)) = matches.peek() {
        let annex_group = annex
            .get_row_group(group)
            .expect("grupo válido; filtros Bloom desabilitados");
        if annex_group.metadata().num_rows()
            != establishments.metadata().row_group(group).num_rows()
        {
            return Err("cadastro e anexo têm grupos com quantidades diferentes de linhas".into());
        }
        let mut batch = Vec::new();
        while let Some((_, index, row)) = matches.next_if(|&(id, _, _)| id == group) {
            batch.push((index, row));
        }
        let extensions = selected_rows(
            annex_group.as_ref(),
            &mut batch.iter().map(|(index, _)| *index),
        )?;
        branches.extend(
            batch
                .into_iter()
                .zip(extensions)
                .map(|((_, row), extension)| group_establishment(row, extension)),
        );
    }
    Ok(branches)
}

fn lookup(dir: &Path, cnpj: &str, profile: &Profile) -> Result<Option<Value>> {
    let root = &cnpj[..8];
    let Some((branches, companies, partners, taxes)) = thread::scope(|scope| -> Result<_> {
        let companies = scope.spawn(|| company_rows(dir, "empresas", root, profile));
        let partners = scope.spawn(|| company_rows(dir, "socios", root, profile));
        let taxes = scope.spawn(|| company_rows(dir, "simples", root, profile));
        let establishments = open(dir, "estabelecimentos", profile)?;
        let order = cnpj.get(8..12);
        let dv = cnpj.get(12..14);
        let mut matches = matching(&establishments, root, "estabelecimentos", profile)?
            .into_iter()
            .filter(|(_, _, row)| {
                order.is_none_or(|order| {
                    row.get("cnpj_ordem").and_then(Value::as_str) == Some(order)
                }) && dv.is_none_or(|dv| row.get("cnpj_dv").and_then(Value::as_str) == Some(dv))
            })
            .peekable();
        if matches.peek().is_none() {
            return Ok(None);
        }
        let branches = load_branches(dir, &establishments, matches, profile)?;
        let companies = companies
            .join()
            .expect("consulta de empresas interrompida")?;
        let partners = partners.join().expect("consulta de sócios interrompida")?;
        let taxes = taxes.join().expect("consulta de Simples interrompida")?;
        Ok(Some((branches, companies, partners, taxes)))
    })?
    else {
        return Ok(None);
    };

    let mut domains = serde_json::Map::new();
    for (table, codes) in [
        (
            "cnaes",
            branches
                .iter()
                .flat_map(|row| {
                    row["atividade_economica"]["cnae_fiscal_secundaria"]
                        .as_str()
                        .unwrap_or_default()
                        .split(',')
                        .chain(row["atividade_economica"]["cnae_fiscal_principal"].as_str())
                })
                .collect::<Vec<_>>(),
        ),
        (
            "motivos",
            branches
                .iter()
                .filter_map(|row| row["situacao"]["motivo_situacao_cadastral"].as_str())
                .collect(),
        ),
        (
            "municipios",
            branches
                .iter()
                .filter_map(|row| row["endereco"]["municipio"].as_str())
                .collect(),
        ),
        (
            "naturezas",
            companies
                .iter()
                .filter_map(|row| row["natureza_juridica"].as_str())
                .collect(),
        ),
        (
            "paises",
            branches
                .iter()
                .map(|row| &row["endereco"])
                .chain(&partners)
                .filter_map(|row| row["pais"].as_str())
                .collect(),
        ),
        (
            "qualificacoes",
            companies
                .iter()
                .filter_map(|row| row["qualificacao_responsavel"].as_str())
                .chain(partners.iter().flat_map(|row| {
                    [
                        row["qualificacao_socio"].as_str(),
                        row["qualificacao_representante_legal"].as_str(),
                    ]
                    .into_iter()
                    .flatten()
                }))
                .collect(),
        ),
    ] {
        let codes: std::collections::HashSet<_> =
            codes.into_iter().filter(|code| !code.is_empty()).collect();
        let mut entries = Vec::new();
        let dictionary = open(dir, table, profile)?;
        let _span = profile.span("ler_dominio", Some(table));
        for group in 0..dictionary.num_row_groups() {
            let group = dictionary
                .get_row_group(group)
                .expect("grupo válido; filtros Bloom desabilitados");
            let rows = selected_rows(
                group.as_ref(),
                &mut (0..group.metadata().num_rows() as usize),
            )?;
            entries.extend(rows.into_iter().filter(|row| {
                row.get("codigo")
                    .and_then(Value::as_str)
                    .is_some_and(|code| codes.contains(code))
            }));
        }
        domains.insert(table.into(), json!(entries));
    }

    let _span = profile.span("montar_resultado", None);
    let first = &branches[0]["cnpj"];
    let found = if branches.iter().all(|branch| branch["cnpj"] == *first) {
        first.clone()
    } else {
        json!(format_root(
            branches[0]["cnpj_basico"]
                .as_str()
                .expect("raiz do estabelecimento")
        ))
    };
    let mut result = json!({
        "cnpj": found, "empresas": companies, "estabelecimentos": branches,
        "socios": partners, "simples": taxes, "dominios": domains,
    });
    normalize_values("", &mut result);
    Ok(Some(result))
}

fn run(args: Vec<OsString>, profile: &Profile) -> Result<Option<Value>> {
    let [_, input] = args.as_slice() else {
        return Err("uso: cnpj <CNPJ> (diretório dos Parquets em CNPJ_DATA_PATH)".into());
    };
    let cnpj = normalize(input.to_str().ok_or("CNPJ inválido")?)?;
    let dir = env::var_os("CNPJ_DATA_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("./tmp/data"));
    lookup(&dir, &cnpj, profile)
}

fn highlight_json(json: &str, cnpj_value: Option<usize>) -> String {
    let mut output = String::with_capacity(json.len());
    let mut chars = json.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let color = match ch {
            '"' => {
                while let Some((_, ch)) = chars.next() {
                    match ch {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        _ => {}
                    }
                }
                if chars.peek().is_some_and(|(_, ch)| *ch == ':') {
                    "\x1b[94m"
                } else if cnpj_value == Some(start) {
                    "\x1b[1;36m"
                } else {
                    "\x1b[32m"
                }
            }
            '-' | '0'..='9' | 't' | 'f' | 'n' => {
                while chars
                    .next_if(|(_, ch)| ch.is_ascii_alphanumeric() || ".+-".contains(*ch))
                    .is_some()
                {}
                if ch == '-' || ch.is_ascii_digit() {
                    "\x1b[33m"
                } else {
                    "\x1b[35m"
                }
            }
            _ => {
                output.push(ch);
                continue;
            }
        };
        let end = chars.peek().map_or(json.len(), |&(index, _)| index);
        output.push_str(color);
        output.push_str(&json[start..end]);
        output.push_str("\x1b[0m");
    }
    output
}

fn render(result: Option<&Value>, terminal: bool, elapsed: u128) -> String {
    let value = json!(result);
    let mut output = if terminal {
        format!("{value:#}")
    } else {
        value.to_string()
    };
    if result.is_some() {
        // A ordem das chaves do Value é alfabética. Acrescente elapsed no final.
        if terminal {
            output.truncate(output.len() - 2);
            output.push_str(&format!(",\n  \"elapsed\": {elapsed}\n}}"));
        } else {
            output.pop();
            output.push_str(&format!(",\"elapsed\":{elapsed}}}"));
        }
    }
    if terminal {
        let key = "\n  \"cnpj\": ";
        let cnpj_value = output.find(key).map(|start| start + key.len());
        highlight_json(&output, cnpj_value)
    } else {
        output
    }
}

fn main() -> ExitCode {
    let start = Instant::now();
    let profile = Profile {
        origin: start,
        events: (env::var_os("CNPJ_PROFILE").as_deref() == Some(std::ffi::OsStr::new("1")))
            .then(|| Mutex::new(Vec::new())),
    };
    let result = {
        let _span = profile.span("consulta", None);
        run(env::args_os().collect(), &profile)
    };
    let status = match result {
        Ok(result) => {
            let elapsed = start.elapsed().as_millis();
            let output = {
                let _span = profile.span("renderizar_json", None);
                render(result.as_ref(), io::stdout().is_terminal(), elapsed)
            };
            let _span = profile.span("escrever_stdout", None);
            println!("{output}");
            ExitCode::from(u8::from(result.is_none()))
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    };
    if let Some(events) = profile.events {
        let events = events.into_inner().expect("perfil indisponível");
        eprintln!("{}", json!({"perfil_cnpj": events}));
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_output_highlights_json_and_formats_cnpj() {
        let result =
            json!({"cnpj": "01.234.567/0001-89", "outro": ["Praça \"A\"", true, -12.5, null]});
        let colored = render(Some(&result), true, 12);
        assert!(
            colored.contains("\x1b[94m\"cnpj\"\x1b[0m: \x1b[1;36m\"01.234.567/0001-89\"\x1b[0m")
        );
        assert!(colored.contains("\x1b[32m\"Praça \\\"A\\\"\"\x1b[0m"));
        assert!(colored.contains("\x1b[35mtrue\x1b[0m"));
        assert!(colored.contains("\x1b[33m-12.5\x1b[0m"));
        assert!(colored.ends_with("\n  \x1b[94m\"elapsed\"\x1b[0m: \x1b[33m12\x1b[0m\n}"));
        assert!(render(Some(&result), false, 12).ends_with(",\"elapsed\":12}"));
        assert_eq!(render(None, true, 12), "\x1b[35mnull\x1b[0m");
    }
}
