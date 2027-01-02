//! Comparação sequencial do par de arquivos com todos os Parquets.
use super::*;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Instant;

#[derive(Default)]
struct Col {
    offsets: Vec<u32>,
    bytes: Vec<u8>,
    nulls: Vec<u8>,
}

fn count(r: &mut impl Read) -> io::Result<usize> {
    let mut buf = [0; 4];
    r.read_exact(&mut buf)?;
    Ok(u32::from_le_bytes(buf) as usize)
}

impl Col {
    fn refill(&mut self, r: &mut impl Read, consumed: usize, n: usize) -> io::Result<()> {
        // O lote Arrow pode terminar no meio de um bloco CNPJ.
        if !self.offsets.is_empty() {
            let skip = self.offsets[consumed];
            self.bytes.drain(..skip as usize);
            self.nulls.drain(..consumed);
            self.offsets.drain(..consumed);
            for x in &mut self.offsets {
                *x -= skip;
            }
            self.offsets.pop();
        }
        let start = self.bytes.len();
        let rows = self.nulls.len();
        for _ in 0..=n {
            self.offsets.push(start as u32 + count(r)? as u32);
        }
        self.bytes.resize(self.offsets[rows + n] as usize, 0);
        self.nulls.resize(rows + n, 0);
        r.read_exact(&mut self.bytes[start..])?;
        r.read_exact(&mut self.nulls[rows..])
    }
    fn push(&mut self, v: Option<&str>) {
        if self.offsets.is_empty() {
            self.offsets.push(0);
        }
        self.nulls.push(u8::from(v.is_none()));
        if let Some(s) = v {
            self.bytes.extend_from_slice(s.as_bytes());
        }
        self.offsets.push(self.bytes.len() as u32);
    }
    fn get(&self, i: usize) -> Option<&str> {
        if self.nulls[i] != 0 {
            return None;
        }
        Some(
            std::str::from_utf8(
                &self.bytes[self.offsets[i] as usize..self.offsets[i + 1] as usize],
            )
            .unwrap(),
        )
    }
    fn id(&self, id: &str) -> Option<&str> {
        self.get(id.parse::<usize>().unwrap() - 1)
    }
}

type Fields = BTreeMap<String, Col>;

fn expand(db: &Database, name: &str, i: usize, fields: &mut Fields) -> io::Result<Block> {
    let Table(names, blocks) = &db.tables[name];
    let block = blocks.get(i).ok_or_else(|| invalid("bloco ausente"))?;
    let bytes = db.read_block(&block)?;
    let codes = db
        .tables
        .get("_lista_cnaes")
        .map_or(&[][..], |t| t.0.as_slice());
    for (j, field) in names.iter().enumerate() {
        let col = fields.entry(field.clone()).or_default();
        let before = col.nulls.len();
        decode_range(&bytes, &block, j, 0, block.2, codes, |_, v| col.push(v))?;
        assert_eq!(col.nulls.len() - before, block.2);
    }
    Ok(block)
}

fn catalog(db: &Database, name: &str) -> io::Result<Fields> {
    let mut fields = Fields::new();
    for i in 0..db.tables[name].1.len() {
        expand(db, name, i, &mut fields)?;
    }
    Ok(fields)
}

fn root_list(db: &Database) -> io::Result<Vec<u32>> {
    let mut ids = vec![u32::MAX];
    let table = &db.tables["_raizes_bitmap"].1;
    for i in 0..table.len() {
        let block = table.get(i).unwrap();
        assert_eq!(block.2, ids.len() - 1);
        let bytes = db.read_block(&block)?;
        for (j, b) in frame_payload(&bytes, &block, 0)?.into_iter().enumerate() {
            for k in 0..8 {
                if b & (1 << k) != 0 {
                    ids.push((i * 65536 + j * 8 + k) as u32);
                }
            }
        }
    }
    Ok(ids)
}

struct Catalogs {
    roots: Vec<u32>,
    dict: BTreeMap<String, Fields>,
    cep: std::collections::HashMap<String, usize>,
    ddd: std::collections::HashMap<String, String>,
}

impl Catalogs {
    fn new(main: &Database, extra: &Database) -> io::Result<Self> {
        let mut dict = BTreeMap::new();
        for (db, names) in [
            (
                main,
                vec![
                    "_bairro",
                    "_cep_bairro",
                    "_catalogo_cep",
                    "_cnae_fiscal_principal",
                ],
            ),
            (
                extra,
                vec![
                    "_logradouro",
                    "_cep_logradouro",
                    "_email_dominios",
                    "_ddd_inferido",
                ],
            ),
        ] {
            for name in names {
                dict.insert(name.to_owned(), catalog(db, name)?);
            }
        }
        let mut cep = std::collections::HashMap::new();
        let codes = &dict["_catalogo_cep"]["cep"];
        for i in 0..codes.nulls.len() {
            let code = codes.get(i).unwrap();
            for name in ["_cep_bairro", "_cep_logradouro"] {
                assert_eq!(dict[name]["cep"].get(i), Some(code));
            }
            cep.insert(code.to_owned(), i);
        }
        let d = &dict["_ddd_inferido"];
        let ddd = (0..d["prefixo"].nulls.len())
            .map(|i| {
                (
                    d["prefixo"].get(i).unwrap().to_owned(),
                    d["ddd"].get(i).unwrap().to_owned(),
                )
            })
            .collect();
        Ok(Self {
            roots: root_list(main)?,
            dict,
            cep,
            ddd,
        })
    }

    fn compare(
        &self,
        table: &str,
        fields: &Fields,
        source: &Fields,
        base: usize,
        n: usize,
        offset: usize,
    ) -> io::Result<()> {
        let mut positions = Vec::new();
        if table == "estabelecimentos" {
            for i in 0..n {
                let cep = fields["cep"].get(i);
                let pos = cep
                    .and_then(|s| s.strip_prefix('#'))
                    .map(|id| id.parse::<usize>().unwrap() - 1);
                let text = if let Some(j) = pos {
                    self.dict["_catalogo_cep"]["cep"].get(j)
                } else {
                    cep
                };
                if text != source["cep"].get(base + i) {
                    return Err(invalid("CEP divergente"));
                }
                positions.push(pos.or_else(|| text.and_then(|v| self.cep.get(v).copied())));
            }
        }
        for (name, col) in source {
            let direct = fields.get(name);
            let root = source.get("cnpj_basico");
            let dictionary = self.dict.get(&format!("_{name}"));
            let by_cep = self.dict.get(&format!("_cep_{name}"));
            for i in 0..n {
                let actual = direct.and_then(|c| c.get(i));
                let expected = col.get(base + i);
                let equal = match name.as_str() {
                    "cnpj_basico" => {
                        self.roots[actual.unwrap().parse::<usize>().unwrap()]
                            == expected.unwrap().parse::<u32>().unwrap()
                    }
                    "cnpj_dv" => {
                        Some(
                            cnpj_digits(
                                root.unwrap().get(base + i).unwrap(),
                                fields["cnpj_ordem"].get(i).unwrap(),
                            )?
                            .as_str(),
                        ) == expected
                    }
                    "razao_social" => {
                        actual
                            .map(|v| restore_company_name(root.unwrap().get(base + i).unwrap(), v))
                            .transpose()?
                            .as_deref()
                            == expected
                    }
                    "cep" => true,
                    "uf" | "municipio" if table == "estabelecimentos" => {
                        if let Some(pair) = fields["_geo_cep"].get(i) {
                            let pair: [Option<String>; 2] = serde_json::from_str(pair)?;
                            pair[usize::from(name == "municipio")].as_deref() == expected
                        } else {
                            self.dict["_catalogo_cep"][name].get(positions[i].unwrap()) == expected
                        }
                    }
                    "bairro" | "logradouro" | "cnae_fiscal_principal" => match actual {
                        Some("4294967295") => {
                            by_cep.unwrap()[name].get(positions[i].unwrap()) == expected
                        }
                        Some(id) => dictionary.unwrap()["texto"].id(id) == expected,
                        None => expected.is_none(),
                    },
                    "ddd_1" | "ddd_2" | "ddd_fax" if actual == Some("\0") => {
                        let cep = source["cep"].get(base + i).unwrap();
                        self.ddd.get(&cep[..3]).map(String::as_str) == expected
                    }
                    "correio_eletronico" => {
                        if let Some(id) = fields["_email_dominio"].get(i) {
                            let domain = self.dict["_email_dominios"]["texto"].id(id).unwrap();
                            expected
                                .and_then(|s| s.strip_prefix(actual.unwrap()))
                                .and_then(|s| s.strip_prefix('@'))
                                == Some(domain)
                        } else {
                            actual == expected
                        }
                    }
                    _ => direct.is_some() && actual == expected,
                };
                if !equal {
                    return Err(io::Error::other(format!(
                        "{table}.{name} divergente na linha {}",
                        offset + i
                    )));
                }
            }
        }
        Ok(())
    }
}

fn check_table(
    dir: &Path,
    name: &str,
    db: &Database,
    extra: &Database,
    catalogs: &Catalogs,
) -> io::Result<()> {
    let start = Instant::now();
    let mut child = Command::new("python3")
        .arg("bench/fluxo.py")
        .arg(dir)
        .arg(name)
        .arg("--todas")
        .stdout(Stdio::piped())
        .spawn()?;
    let mut reader = BufReader::with_capacity(262144, child.stdout.take().unwrap());
    let mut header = String::new();
    reader.read_line(&mut header)?;
    let names: Vec<String> = serde_json::from_str(&header)?;
    let mut source = Fields::new();
    let mut offset = 0;
    let mut block_index = 0;
    let mut extra_index = 0;
    let join_extra =
        matches!(name, "estabelecimentos" | "simples") && extra.tables.contains_key(name);
    let mut rows = 0;
    let mut base = 0;
    while block_index < db.tables[name].1.len() {
        let next = if join_extra {
            extra.tables[name].1.get(extra_index)
        } else {
            db.tables[name].1.get(block_index)
        }
        .ok_or_else(|| invalid("bloco ausente"))?;
        while rows - base < next.2 {
            let n = count(&mut reader)?;
            if n == 0 {
                return Err(invalid("faltam linhas no Parquet"));
            }
            for field in &names {
                source
                    .entry(field.clone())
                    .or_default()
                    .refill(&mut reader, base, n)?;
            }
            rows = rows - base + n;
            base = 0;
        }
        let mut cols = Fields::new();
        let mut other = Fields::new();
        let annex_block = if join_extra {
            let block = expand(extra, name, extra_index, &mut other)?;
            extra_index += 1;
            Some(block)
        } else {
            None
        };
        let mut n = 0;
        loop {
            let b = expand(db, name, block_index, &mut cols)?;
            block_index += 1;
            if b.2 == 0 || base + n + b.2 > rows {
                return Err(invalid("limites de bloco inválidos"));
            }
            if let Some(roots) = source.get("cnpj_basico") {
                assert_eq!(roots.get(base + n), Some(b.0.as_str()));
                assert_eq!(roots.get(base + n + b.2 - 1), Some(b.1.as_str()));
            }
            n += b.2;
            if annex_block.as_ref().is_none_or(|block| n >= block.2) {
                break;
            }
        }
        if let Some(x) = annex_block {
            assert_eq!(n, x.2);
            let roots = &source["cnpj_basico"];
            assert_eq!(roots.get(base), Some(x.0.as_str()));
            assert_eq!(roots.get(base + n - 1), Some(x.1.as_str()));
            for (key, col) in other {
                if let Some(prev) = cols.insert(key.clone(), col) {
                    let current = &cols[&key];
                    if prev.bytes != current.bytes
                        || prev.offsets != current.offsets
                        || prev.nulls != current.nulls
                    {
                        return Err(io::Error::other(format!(
                            "chave {name}.{key} desalinhada no bloco {extra_index}"
                        )));
                    }
                }
            }
        }
        catalogs.compare(name, &cols, &source, base, n, offset)?;
        base += n;
        offset += n;
    }
    if base != rows || count(&mut reader)? != 0 {
        return Err(invalid("linhas excedentes no Parquet"));
    }
    assert!(child.wait()?.success());
    assert_eq!(block_index, db.tables[name].1.len());
    if join_extra {
        assert_eq!(extra_index, extra.tables[name].1.len());
    }
    eprintln!(
        "{name} {offset} linhas em {:.2}s",
        start.elapsed().as_secs_f64()
    );
    Ok(())
}

#[test]
#[ignore = "requer os Parquets e o par otimizado completo"]
fn comparar_parquet() -> io::Result<()> {
    let dir = std::env::var("PARQUETS").unwrap_or_else(|_| "tmp/data".into());
    let dest = std::env::var("DUPLA").unwrap_or_else(|_| "tmp/dupla/veloz".into());
    let main = Database::open(&Path::new(&dest).join("principal.cnpj"))?;
    let extra = Database::open(&Path::new(&dest).join("anexo.cnpj"))?;
    for db in [&main, &extra] {
        if db.file.metadata()?.len() >= 2_000_000_000 {
            return Err(invalid("arquivo deve ter menos de 2 GB"));
        }
        // O verificador percorre todos os blocos. Desfaz a dica de leitura aleatória da CLI.
        #[cfg(target_os = "linux")]
        unsafe {
            libc::posix_fadvise(db.file.as_raw_fd(), 0, 0, libc::POSIX_FADV_SEQUENTIAL);
        }
    }
    let catalogs = Catalogs::new(&main, &extra)?;
    for name in [
        "cnaes",
        "motivos",
        "municipios",
        "naturezas",
        "paises",
        "qualificacoes",
        "estabelecimentos",
        "empresas",
        "simples",
        "socios",
    ] {
        check_table(
            Path::new(&dir),
            name,
            if name == "socios" { &extra } else { &main },
            &extra,
            &catalogs,
        )?;
    }
    Ok(())
}

#[test]
fn decodifica_intervalos_compactos() {
    fn selected(data: &[u8], codes: &[String]) -> io::Result<Vec<Option<String>>> {
        let mut got = Vec::new();
        decode_selected(data, 4, 1..4, codes, |_, text| {
            got.push(text.map(str::to_owned))
        })?;
        Ok(got)
    }
    let codes = vec!["1234567".to_string(), "7654321".to_string()];
    assert_eq!(
        selected(&[16, 1, 0, 255, 2, 0, 0, 1, 0, 0, 0], &codes).unwrap(),
        [Some(String::new()), None, Some("7654321,1234567".into())]
    );
    assert!(selected(&[16, 0, 0, 0, 1, 2, 0], &codes).is_err());
    assert_eq!(
        selected(b"\x0f\xff\0\x01\xff\xff\0\0\xff1800010118990101", &[]).unwrap(),
        [
            Some("00000000".into()),
            Some("19000101".into()),
            Some("18990101".into())
        ]
    );
    assert_eq!(
        selected(b"\x0e\0\0\x01\xff\0\0\0\xff\0\0\0\xff12345678", &[]).unwrap(),
        [
            Some(String::new()),
            Some("#1".into()),
            Some("12345678".into())
        ]
    );
}

#[test]
fn preserva_linhas_quando_bloco_cruza_lotes() {
    let mut col = Col::default();
    col.push(Some("primeiro"));
    col.push(None);
    col.push(Some("último"));
    let mut next = Vec::new();
    for offset in [0u32, 0, 3] {
        next.extend(offset.to_le_bytes());
    }
    next.extend(b"abc\0\0");
    col.refill(&mut &next[..], 1, 2).unwrap();
    assert_eq!(
        (0..4).map(|i| col.get(i)).collect::<Vec<_>>(),
        [None, Some("último"), Some(""), Some("abc")]
    );
}
