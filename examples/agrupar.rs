//! Gera simultaneamente os formatos por registro e por coluna a partir dos Parquets.
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

const LIMIT: u64 = 2_000_000_000;
const TABLES: [&str; 4] = ["empresas", "estabelecimentos", "simples", "socios"];

fn number(out: &mut Vec<u8>, mut n: usize) {
    while n >= 128 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn read_u32(input: &mut impl Read) -> io::Result<usize> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes) as usize)
}

#[derive(Default)]
struct Column {
    offsets: Vec<usize>,
    bytes: Vec<u8>,
    null: Vec<u8>,
}

impl Column {
    fn load(&mut self, input: &mut impl Read, rows: usize) -> io::Result<()> {
        self.offsets.clear();
        for _ in 0..=rows {
            self.offsets.push(read_u32(input)?);
        }
        self.bytes.resize(self.offsets[rows], 0);
        input.read_exact(&mut self.bytes)?;
        self.null.resize(rows, 0);
        input.read_exact(&mut self.null)
    }

    fn value(&self, i: usize) -> Option<&[u8]> {
        (self.null[i] == 0).then(|| &self.bytes[self.offsets[i]..self.offsets[i + 1]])
    }
}

struct Stream {
    child: Child,
    input: BufReader<ChildStdout>,
    names: Vec<String>,
    cols: Vec<Column>,
    pos: usize,
    rows: usize,
    root: Option<u32>,
}

impl Stream {
    fn open(dir: &Path, name: &str) -> io::Result<Self> {
        let mut child = Command::new("python3")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/bench/fluxo.py"))
            .arg(dir)
            .arg(name)
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = BufReader::with_capacity(262144, child.stdout.take().unwrap());
        let mut line = String::new();
        input.read_line(&mut line)?;
        let names: Vec<String> = serde_json::from_str(&line)?;
        let cols = (0..=names.len()).map(|_| Column::default()).collect();
        let mut stream = Self {
            child,
            input,
            names,
            cols,
            pos: 0,
            rows: 0,
            root: None,
        };
        stream.advance()?;
        Ok(stream)
    }

    fn advance(&mut self) -> io::Result<()> {
        if self.pos == self.rows {
            self.rows = read_u32(&mut self.input)?;
            self.pos = 0;
            if self.rows == 0 {
                if !self.child.wait()?.success() {
                    return Err(io::Error::other("falha ao ler Parquet"));
                }
                self.root = None;
                return Ok(());
            }
            for col in &mut self.cols {
                col.load(&mut self.input, self.rows)?;
            }
        }
        let key = self.cols[0].value(self.pos).unwrap_or_default();
        if key.len() != 8 || !key.iter().all(u8::is_ascii_digit) {
            return Err(io::Error::other("raiz inválida"));
        }
        let root = key.iter().fold(0u32, |n, b| n * 10 + u32::from(*b - b'0'));
        if self.root.is_some_and(|prev| prev > root) {
            return Err(io::Error::other("raízes fora de ordem"));
        }
        self.root = Some(root);
        Ok(())
    }
}

#[derive(Default)]
struct Field {
    lengths: Vec<u8>,
    data: Vec<u8>,
    begin: (usize, usize),
}

struct Batch {
    upper: u32,
    count: usize,
    records: Vec<u8>,
    directory: Vec<u8>,
    fields: Vec<Vec<Field>>,
}

impl Batch {
    fn new(streams: &[Stream]) -> Self {
        Self {
            upper: 0,
            count: 0,
            records: vec![],
            directory: vec![],
            fields: streams
                .iter()
                .map(|s| s.names.iter().map(|_| Field::default()).collect())
                .collect(),
        }
    }

    fn add(&mut self, root: u32, streams: &mut [Stream], matrix: usize) -> io::Result<()> {
        self.upper = root;
        self.count += 1;
        self.directory.extend(root.to_le_bytes());
        let start = self.records.len();
        for (table, stream) in streams.iter_mut().enumerate() {
            let mut rows = 0;
            let mut matrix_pos = 0;
            let table_start = self.records.len();
            if table == 1 {
                for field in &mut self.fields[table] {
                    field.begin = (field.lengths.len(), field.data.len());
                }
            }
            while stream.root == Some(root) {
                let move_first =
                    table == 1 && rows > 0 && stream.cols[matrix].value(stream.pos) == Some(b"1");
                let row_start = self.records.len();
                for (col, field) in stream.cols[1..].iter().zip(&mut self.fields[table]) {
                    let prev = (field.lengths.len(), field.data.len());
                    let value = col.value(stream.pos);
                    let tag = value.map_or(0, |v| v.len() + 1);
                    number(&mut self.records, tag);
                    number(&mut field.lengths, tag);
                    if let Some(v) = value {
                        self.records.extend_from_slice(v);
                        field.data.extend_from_slice(v);
                    }
                    if move_first {
                        let sizes = (field.lengths.len() - prev.0, field.data.len() - prev.1);
                        field.lengths[field.begin.0..].rotate_right(sizes.0);
                        field.data[field.begin.1..].rotate_right(sizes.1);
                    }
                }
                if move_first {
                    let size = self.records.len() - row_start;
                    self.records[table_start..].rotate_right(size);
                    matrix_pos = rows;
                }
                rows += 1;
                stream.pos += 1;
                stream.advance()?;
            }
            number(&mut self.directory, rows);
            if table == 1 && rows > 1 {
                number(&mut self.directory, matrix_pos);
            }
        }
        number(&mut self.directory, self.records.len() - start);
        Ok(())
    }

    fn encode(self) -> io::Result<(u32, Vec<u8>, Vec<u8>)> {
        let mut z = zstd::bulk::Compressor::new(3)?;
        let mut row = Vec::new();
        let mut column = Vec::new();
        let mut frame = |out: &mut Vec<u8>, raw: &[u8]| -> io::Result<()> {
            let encoded = z.compress(raw)?;
            out.extend((raw.len() as u32).to_le_bytes());
            out.extend((encoded.len() as u32).to_le_bytes());
            out.extend(encoded);
            Ok(())
        };
        frame(&mut row, &self.directory)?;
        column.extend_from_slice(&row);
        frame(&mut row, &self.records)?;
        for mut field in self.fields.into_iter().flatten() {
            field.lengths.extend(field.data);
            frame(&mut column, &field.lengths)?;
        }
        Ok((self.upper, row, column))
    }
}

struct Parts {
    dir: PathBuf,
    magic: [u8; 8],
    file: Option<BufWriter<File>>,
    size: u64,
    entries: Vec<u8>,
    ends: Vec<u32>,
}

impl Parts {
    fn new(dir: PathBuf, magic: [u8; 8]) -> io::Result<Self> {
        fs::create_dir(&dir)?;
        Ok(Self {
            dir,
            magic,
            file: None,
            size: 0,
            entries: vec![],
            ends: vec![],
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        if let Some(mut out) = self.file.take() {
            out.write_all(&self.entries)?;
            out.write_all(&(self.entries.len() as u32).to_le_bytes())?;
            out.flush()?;
            assert!(out.stream_position()? <= LIMIT);
            self.ends.push(u32::from_le_bytes(
                self.entries[self.entries.len() - 12..self.entries.len() - 8]
                    .try_into()
                    .unwrap(),
            ));
            self.entries.clear();
        }
        Ok(())
    }
    fn push(&mut self, upper: u32, block: &[u8]) -> io::Result<()> {
        let n = block.len() as u64;
        if 8 + n + 12 + 4 > LIMIT {
            return Err(io::Error::other("bloco maior que o limite"));
        }
        if self.size + n + self.entries.len() as u64 + 12 + 4 > LIMIT {
            self.flush()?;
        }
        if self.file.is_none() {
            let path = self.dir.join(format!("{:04}.cnpj", self.ends.len()));
            let mut out = BufWriter::new(File::create_new(path)?);
            out.write_all(&self.magic)?;
            self.file = Some(out);
            self.size = 8;
        }
        self.entries.extend(upper.to_le_bytes());
        self.entries.extend((self.size as u32).to_le_bytes());
        self.entries.extend((n as u32).to_le_bytes());
        self.file.as_mut().unwrap().write_all(block)?;
        self.size += n;
        Ok(())
    }
    fn finish(mut self, streams: &[Stream]) -> io::Result<()> {
        self.flush()?;
        let schema: Vec<_> = streams.iter().map(|s| &s.names).collect();
        let manifest = serde_json::json!({"campos":schema,"limites":self.ends});
        fs::write(self.dir.join("indice.json"), serde_json::to_vec(&manifest)?)
    }
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 3 {
        return Err(io::Error::other("uso: agrupar PARQUETS DESTINO"));
    }
    let dest = Path::new(&args[2]);
    fs::create_dir(dest)?;
    let mut streams = TABLES
        .iter()
        .map(|name| Stream::open(Path::new(&args[1]), name))
        .collect::<io::Result<Vec<_>>>()?;
    let mut row = Parts::new(dest.join("registro"), *b"CNPJREG1")?;
    let mut col = Parts::new(dest.join("coluna"), *b"CNPJCOL1")?;
    let matrix = streams[1]
        .names
        .iter()
        .position(|n| n == "identificador_matriz_filial")
        .unwrap()
        + 1;
    let mut total = 0;
    let mut pending = std::collections::VecDeque::new();
    loop {
        let mut batch = Batch::new(&streams);
        while batch.count < 2048 && batch.records.len() < 4_000_000 {
            let Some(root) = streams.iter().filter_map(|s| s.root).min() else {
                break;
            };
            batch.add(root, &mut streams, matrix)?;
        }
        if batch.count == 0 {
            break;
        }
        total += batch.count;
        pending.push_back(std::thread::spawn(move || batch.encode()));
        if pending.len() >= 4 {
            let (upper, a, b) = pending.pop_front().unwrap().join().unwrap()?;
            row.push(upper, &a)?;
            col.push(upper, &b)?;
        }
        if total % 1048576 == 0 {
            eprintln!("{total} raízes");
        }
    }
    for job in pending {
        let (upper, a, b) = job.join().unwrap()?;
        row.push(upper, &a)?;
        col.push(upper, &b)?;
    }
    row.finish(&streams)?;
    col.finish(&streams)?;
    eprintln!("{total} raízes");
    Ok(())
}
