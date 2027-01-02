//! Leitura por faixa de raiz. Cada bloco contém as quatro tabelas da consulta.
use super::{as_text, invalid, take};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const TABLES: [&str; 4] = ["empresas", "estabelecimentos", "simples", "socios"];

#[derive(Deserialize)]
struct Index {
    limites: Vec<u32>,
    campos: [Vec<String>; 4],
}

fn word(input: &mut &[u8]) -> io::Result<usize> {
    Ok(u32::from_le_bytes(take(input, 4)?.try_into().unwrap()) as usize)
}

fn number(input: &mut &[u8]) -> io::Result<usize> {
    let mut value = 0;
    for shift in (0..32).step_by(7) {
        let byte = take(input, 1)?[0];
        value |= usize::from(byte & 127) << shift;
        if byte < 128 {
            return Ok(value);
        }
    }
    Err(invalid("inteiro inválido"))
}

fn frame(input: &mut &[u8], decoder: &mut zstd::bulk::Decompressor) -> io::Result<Vec<u8>> {
    let raw = word(input)?;
    let compressed = word(input)?;
    if raw > 128 * 1024 * 1024 {
        return Err(invalid("quadro excessivo"));
    }
    let data = decoder.decompress(take(input, compressed)?, raw)?;
    if data.len() != raw {
        return Err(invalid("quadro incompleto"));
    }
    Ok(data)
}

struct Part {
    file: File,
    column: bool,
    entries: Vec<[u32; 3]>,
}

impl Part {
    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        let column = match &magic {
            b"CNPJREG1" => false,
            b"CNPJCOL1" => true,
            _ => return Err(invalid("assinatura de parte inválida")),
        };
        let end = file.seek(SeekFrom::End(-4))?;
        let mut length = [0; 4];
        file.read_exact(&mut length)?;
        let len = u32::from_le_bytes(length);
        if len % 12 != 0 || u64::from(len) > end || len > 64 * 1024 * 1024 {
            return Err(invalid("índice de parte inválido"));
        }
        file.seek(SeekFrom::Start(end - u64::from(len)))?;
        let mut bytes = vec![0; len as usize];
        file.read_exact(&mut bytes)?;
        let mut entries = Vec::new();
        let mut input = &bytes[..];
        while !input.is_empty() {
            entries.push([
                word(&mut input)? as u32,
                word(&mut input)? as u32,
                word(&mut input)? as u32,
            ]);
        }
        Ok(Self {
            file,
            column,
            entries,
        })
    }

    fn block(&mut self, root: u32) -> io::Result<Vec<u8>> {
        let i = self.entries.partition_point(|entry| entry[0] < root);
        let &[_, start, len] = self
            .entries
            .get(i)
            .ok_or_else(|| invalid("raiz fora da parte"))?;
        if len > 128 * 1024 * 1024 {
            return Err(invalid("bloco excessivo"));
        }
        self.file.seek(SeekFrom::Start(start.into()))?;
        let mut data = vec![0; len as usize];
        self.file.read_exact(&mut data)?;
        Ok(data)
    }
}

#[derive(Default)]
struct Location {
    before: [usize; 4],
    counts: [usize; 4],
    totals: [usize; 4],
    matrix: usize,
    offset: usize,
    length: usize,
}

fn locate(mut input: &[u8], root: u32) -> io::Result<Location> {
    let mut loc = Location::default();
    while !input.is_empty() {
        let key = word(&mut input)? as u32;
        for t in 0..4 {
            let n = number(&mut input)?;
            if n > 1_000_000 {
                return Err(invalid("contagem excessiva"));
            }
            if t == 1 && n > 1 {
                let matrix = number(&mut input)?;
                if matrix >= n {
                    return Err(invalid("posição de matriz inválida"));
                }
                if key == root {
                    loc.matrix = matrix;
                }
            }
            if key == root {
                loc.before[t] = loc.totals[t];
                loc.counts[t] = n;
            }
            loc.totals[t] += n;
        }
        let bytes = number(&mut input)?;
        if key < root {
            loc.offset += bytes;
        }
        if key == root {
            loc.length = bytes;
        }
    }
    Ok(loc)
}

// Elimina uma filial assim que sua ordem ou DV divergir, antes de alocar os demais campos.
fn field_value(
    input: &mut &[u8],
    tag: usize,
    row: &mut Option<Map<String, Value>>,
    name: &str,
    key: &str,
) -> io::Result<()> {
    let bytes = take(input, tag.saturating_sub(1))?;
    if row.is_none() {
        return Ok(());
    }
    let expected = match name {
        "cnpj_ordem" => key.get(8..12),
        "cnpj_dv" => key.get(12..14),
        _ => None,
    };
    if expected.is_some_and(|v| v.as_bytes() != bytes) {
        *row = None;
    } else if let Some(fields) = row {
        let value = if tag == 0 {
            Value::Null
        } else {
            Value::String(as_text(bytes)?.to_owned())
        };
        fields.insert(name.to_owned(), value);
    }
    Ok(())
}

fn read_column(
    mut input: &[u8],
    total: usize,
    first: usize,
    rows: &mut [Option<Map<String, Value>>],
    key: &str,
    name: &str,
) -> io::Result<()> {
    let mut skip = 0;
    let mut tags = Vec::with_capacity(rows.len());
    for i in 0..total {
        let tag = number(&mut input)?;
        if i < first {
            skip += tag.saturating_sub(1);
        } else if i < first + rows.len() {
            tags.push(tag);
        }
    }
    take(&mut input, skip)?;
    for (row, tag) in rows.iter_mut().zip(tags) {
        field_value(&mut input, tag, row, name, key)?;
    }
    Ok(())
}

fn lookup(part: Option<&mut Part>, index: &Index, key: &str, root: u32) -> io::Result<Value> {
    let mut result = json!({"empresas":[],"estabelecimentos":[],"simples":[],"socios":[]});
    let Some(part) = part else { return Ok(result) };
    let data = part.block(root)?;
    let mut input = &data[..];
    let mut decoder = zstd::bulk::Decompressor::new()?;
    let loc = locate(&frame(&mut input, &mut decoder)?, root)?;
    if loc.length == 0 {
        return Ok(result);
    }
    let raw = if part.column {
        Vec::new()
    } else {
        frame(&mut input, &mut decoder)?
    };
    let mut record = if part.column {
        &[][..]
    } else {
        let mut bytes = &raw[..];
        take(&mut bytes, loc.offset)?;
        take(&mut bytes, loc.length)?
    };
    for (t, name) in TABLES.iter().enumerate() {
        let mut rows = vec![Some(Map::new()); loc.counts[t]];
        if part.column {
            for field in &index.campos[t] {
                if rows.is_empty() || (t == 1 && rows.iter().all(Option::is_none)) {
                    let _raw = word(&mut input)?;
                    let n = word(&mut input)?;
                    take(&mut input, n)?;
                    continue;
                }
                let column = frame(&mut input, &mut decoder)?;
                read_column(&column, loc.totals[t], loc.before[t], &mut rows, key, field)?;
            }
        } else {
            for row in &mut rows {
                for field in &index.campos[t] {
                    let tag = number(&mut record)?;
                    field_value(&mut record, tag, row, field, key)?;
                }
            }
        }
        if t == 1 && loc.matrix > 0 {
            rows[..=loc.matrix].rotate_left(1);
        }
        result[*name] = Value::Array(
            rows.into_iter()
                .flatten()
                .map(|mut row| {
                    row.insert("cnpj_basico".into(), json!(&key[..8]));
                    Value::Object(row)
                })
                .collect(),
        );
    }
    if !record.is_empty() || !input.is_empty() {
        return Err(invalid("dados excedentes no bloco"));
    }
    Ok(result)
}

pub(super) fn run(dir: &Path, keys: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let index: Index = serde_json::from_slice(&fs::read(dir.join("indice.json"))?)?;
    let mut parts: Vec<Option<Part>> = index.limites.iter().map(|_| None).collect();
    for key in keys {
        let key = super::normalize(key)?;
        let start = std::time::Instant::now();
        let root = key[..8].parse::<u32>().unwrap_or(u32::MAX);
        let i = index.limites.partition_point(|&end| end < root);
        let part = if let Some(slot) = parts.get_mut(i) {
            if slot.is_none() {
                *slot = Some(Part::open(&dir.join(format!("{i:04}.cnpj")))?);
            }
            slot.as_mut()
        } else {
            None
        };
        let data = lookup(part, &index, &key, root)?;
        println!(
            "{}",
            json!({"dados":data,"consulta_ms":start.elapsed().as_secs_f64()*1000.0})
        );
    }
    Ok(())
}
