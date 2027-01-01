use parquet::file::reader::{FileReader, SerializedFileReader};
use parquet::{record::RowAccessor, schema::types::Type};
use serde_json::{Value, json};
use std::{
    env,
    error::Error,
    ffi::OsString,
    fs::File,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::ExitCode,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Parquet = SerializedFileReader<File>;

fn open(dir: &Path, table: &str) -> Result<Parquet> {
    let path = dir.join(format!("{table}.parquet"));
    let file = File::open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(SerializedFileReader::new(file)?)
}

fn normalize(input: &str) -> Result<String> {
    let bytes = input.as_bytes();
    let digits = match bytes {
        a if a.len() == 14 => input.to_owned(),
        [
            a,
            b,
            b'.',
            c,
            d,
            e,
            b'.',
            f,
            g,
            h,
            b'/',
            i,
            j,
            k,
            l,
            b'-',
            m,
            n,
        ] => [*a, *b, *c, *d, *e, *f, *g, *h, *i, *j, *k, *l, *m, *n]
            .iter()
            .map(|&byte| char::from(byte))
            .collect(),
        _ => String::new(),
    };
    if digits.len() != 14 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("informe um CNPJ de 14 dígitos, com ou sem pontuação".into());
    }
    Ok(digits)
}

fn matching(reader: &Parquet, root: &str) -> Result<Vec<(usize, usize, Value)>> {
    let schema = reader.metadata().file_metadata().schema();
    let key = schema.get_fields().first().ok_or("schema sem colunas")?;
    let key_schema = Type::group_type_builder(schema.name())
        .with_fields(vec![key.clone()])
        .build()?;
    let mut lo = 0;
    let mut hi = reader.num_row_groups();
    // A fonte ordena as linhas pela raiz. O grupo anterior à primeira
    // raiz maior ou igual pode conter o início das correspondências.
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let group = reader.get_row_group(mid)?;
        let row = group
            .get_row_iter(Some(key_schema.clone()))?
            .next()
            .ok_or("grupo sem linhas")??;
        if row.get_string(0)?.as_str() < root {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }

    let mut matches = Vec::new();
    for group in lo.saturating_sub(1)..reader.num_row_groups() {
        for (index, row) in reader.get_row_group(group)?.get_row_iter(None)?.enumerate() {
            let row = row?;
            let key = row.get_string(0)?.as_str();
            if key > root {
                return Ok(matches);
            }
            if key == root {
                matches.push((group, index, row.to_json_value()));
            }
        }
    }
    Ok(matches)
}

fn company_rows(dir: &Path, table: &str, root: &str) -> Result<Vec<Value>> {
    Ok(matching(&open(dir, table)?, root)?
        .into_iter()
        .map(|(_, _, row)| row)
        .collect())
}

fn lookup(dir: &Path, cnpj: &str) -> Result<Option<Value>> {
    let root = &cnpj[..8];
    let establishments = open(dir, "estabelecimentos")?;
    let matches: Vec<_> = matching(&establishments, root)?
        .into_iter()
        .filter(|(_, _, row)| row["cnpj_ordem"] == cnpj[8..12] && row["cnpj_dv"] == cnpj[12..])
        .collect();
    if matches.is_empty() {
        return Ok(None);
    }

    let annex = open(dir, "estabelecimentos-anexo")?;
    if establishments.metadata().num_row_groups() != annex.metadata().num_row_groups() {
        return Err("cadastro e anexo têm quantidades diferentes de grupos de linhas".into());
    }
    let mut branches = Vec::new();
    for (group, index, row) in matches {
        let annex_group = annex.get_row_group(group)?;
        if annex_group.metadata().num_rows()
            != establishments.metadata().row_group(group).num_rows()
        {
            return Err("cadastro e anexo têm grupos com quantidades diferentes de linhas".into());
        }
        let extension = annex_group
            .get_row_iter(None)?
            .nth(index)
            .ok_or("linha ausente no anexo")??
            .to_json_value();
        branches.push(json!({"cadastro": row, "anexo": extension}));
    }

    let companies = company_rows(dir, "empresas", root)?;
    let partners = company_rows(dir, "socios", root)?;
    let taxes = company_rows(dir, "simples", root)?;

    let mut domains = serde_json::Map::new();
    for (table, codes) in [
        (
            "cnaes",
            branches
                .iter()
                .flat_map(|row| {
                    row["anexo"]["cnae_fiscal_secundaria"]
                        .as_str()
                        .unwrap_or_default()
                        .split(',')
                        .chain(row["cadastro"]["cnae_fiscal_principal"].as_str())
                })
                .collect::<Vec<_>>(),
        ),
        (
            "motivos",
            branches
                .iter()
                .filter_map(|row| row["cadastro"]["motivo_situacao_cadastral"].as_str())
                .collect(),
        ),
        (
            "municipios",
            branches
                .iter()
                .filter_map(|row| row["anexo"]["municipio"].as_str())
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
                .map(|row| &row["cadastro"])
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
        for row in open(dir, table)?.get_row_iter(None)? {
            let row = row?.to_json_value();
            if row["codigo"]
                .as_str()
                .is_some_and(|code| codes.contains(code))
            {
                entries.push(row);
            }
        }
        domains.insert(table.into(), json!(entries));
    }

    Ok(Some(json!({
        "cnpj": cnpj, "empresas": companies, "estabelecimentos": branches,
        "socios": partners, "simples": taxes, "dominios": domains,
    })))
}

fn run(args: Vec<OsString>) -> Result<Option<Value>> {
    let [_, input] = args.as_slice() else {
        return Err("uso: cnpj <CNPJ> (diretório dos Parquets em CNPJ_DATA_PATH)".into());
    };
    let cnpj = normalize(input.to_str().ok_or("CNPJ inválido")?)?;
    let dir = env::var_os("CNPJ_DATA_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("./tmp/data"));
    lookup(&dir, &cnpj)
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

fn render(result: Option<&Value>, terminal: bool) -> String {
    let mut value = json!(result);
    if !terminal {
        return value.to_string();
    }
    if let Some(cnpj) = value["cnpj"].as_str() {
        let formatted = format!(
            "{}.{}.{}/{}-{}",
            &cnpj[..2],
            &cnpj[2..5],
            &cnpj[5..8],
            &cnpj[8..12],
            &cnpj[12..]
        );
        value["cnpj"] = Value::String(formatted);
    }
    let pretty = format!("{value:#}");
    let key = "\n  \"cnpj\": ";
    let cnpj_value = pretty.find(key).map(|start| start + key.len());
    highlight_json(&pretty, cnpj_value)
}

fn main() -> ExitCode {
    match run(env::args_os().collect()) {
        Ok(result) => {
            println!("{}", render(result.as_ref(), io::stdout().is_terminal()));
            ExitCode::from(u8::from(result.is_none()))
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_output_highlights_json_and_formats_cnpj() {
        let result = json!({"cnpj": "01234567000189", "outro": ["Praça \"A\"", true, -12.5, null]});
        let colored = render(Some(&result), true);
        assert!(
            colored.contains("\x1b[94m\"cnpj\"\x1b[0m: \x1b[1;36m\"01.234.567/0001-89\"\x1b[0m")
        );
        assert!(colored.contains("\x1b[32m\"Praça \\\"A\\\"\"\x1b[0m"));
        assert!(colored.contains("\x1b[35mtrue\x1b[0m"));
        assert!(colored.contains("\x1b[33m-12.5\x1b[0m"));
        assert_eq!(render(Some(&result), false), result.to_string());
        assert_eq!(render(None, true), "\x1b[35mnull\x1b[0m");
    }
}
