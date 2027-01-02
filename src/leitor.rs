use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value, json};

#[derive(Clone, Deserialize)]
struct Block(String, String, usize, Vec<u64>);

#[derive(Deserialize)]
struct Table(Vec<String>, Blocks);

#[derive(Deserialize)]
#[serde(untagged)]
enum Blocks {
    Owned(Vec<Block>),
    #[serde(skip)]
    Mapped {
        map: Arc<Vec<u8>>,
        start: usize,
        count: usize,
        width: usize,
    },
}

impl Blocks {
    fn len(&self) -> usize {
        match self {
            Self::Owned(blocks) => blocks.len(),
            Self::Mapped { count, .. } => *count,
        }
    }

    fn record(&self, index: usize) -> Option<&[u8]> {
        let Self::Mapped {
            map,
            start,
            count,
            width,
        } = self
        else {
            return None;
        };
        if index >= *count {
            return None;
        }
        let width = 20 + width * 4;
        let pos = start + index * width;
        map.get(pos..pos + width)
    }

    fn get(&self, index: usize) -> Option<Block> {
        if let Self::Owned(blocks) = self {
            return blocks.get(index).cloned();
        }
        let raw = self.record(index)?;
        let text = |bytes: &[u8]| {
            std::str::from_utf8(bytes)
                .ok()
                .map(|s| s.trim_end_matches('\0').to_owned())
        };
        let rows = u32::from_le_bytes(raw[16..20].try_into().unwrap()) as usize;
        let offsets = raw[20..]
            .chunks_exact(4)
            .map(|bytes| u64::from(u32::from_le_bytes(bytes.try_into().unwrap())))
            .collect();
        Some(Block(text(&raw[..8])?, text(&raw[8..16])?, rows, offsets))
    }

    fn lower_bound(&self, key: &str) -> usize {
        if let Self::Owned(blocks) = self {
            return blocks.partition_point(|block| block.1.as_str() < key);
        }
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let raw = self.record(mid).unwrap();
            let high = &raw[8..16];
            let end = high.iter().position(|&byte| byte == 0).unwrap_or(8);
            if &high[..end] < key.as_bytes() {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }
}

struct Database {
    file: File,
    tables: BTreeMap<String, Table>,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn decode(
    bytes: &[u8],
    block: &Block,
    column: usize,
    visit: impl FnMut(usize, Option<&str>),
) -> io::Result<()> {
    decode_range(bytes, block, column, 0, block.2, &[], visit)
}

fn decode_range(
    bytes: &[u8],
    block: &Block,
    column: usize,
    first_row: usize,
    end_row: usize,
    codes: &[String],
    mut visit: impl FnMut(usize, Option<&str>),
) -> io::Result<()> {
    if first_row < end_row && block.2 > 8192 && end_row < block.2 / 2 {
        let frame = compressed_frame(bytes, block, column)?;
        let mut stream = zstd::stream::read::Decoder::with_buffer(&frame[4..])?;
        let mut marker = [0; 1];
        stream.read_exact(&mut marker)?;
        if marker == [11] {
            let mut cursor = 0;
            let mut discard = [0; 32768];
            let mut data = Vec::new();
            while cursor < end_row {
                let mut header = [0; 8];
                stream.read_exact(&mut header)?;
                let rows = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
                let length = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
                if rows == 0 || cursor + rows > block.2 {
                    return Err(invalid("contagem inválida no grupo"));
                }
                if cursor + rows > first_row {
                    data.resize(length, 0);
                    stream.read_exact(&mut data)?;
                    decode_selected(
                        &data,
                        rows,
                        first_row.saturating_sub(cursor)..(end_row - cursor).min(rows),
                        codes,
                        |index, value| visit(cursor + index, value),
                    )?;
                } else {
                    let mut pending = length;
                    while pending > 0 {
                        let n = pending.min(discard.len());
                        stream.read_exact(&mut discard[..n])?;
                        pending -= n;
                    }
                }
                cursor += rows;
            }
            return Ok(());
        }
    }
    let decoded = frame_payload(bytes, block, column)?;
    if decoded.first() == Some(&11) {
        let mut raw = &decoded[1..];
        let mut cursor = 0;
        while !raw.is_empty() {
            let rows = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap()) as usize;
            let length = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap()) as usize;
            let data = take(&mut raw, length)?;
            if cursor < end_row && cursor + rows > first_row {
                decode_selected(
                    data,
                    rows,
                    first_row.saturating_sub(cursor)..(end_row - cursor).min(rows),
                    codes,
                    |index, value| visit(cursor + index, value),
                )?;
            }
            cursor += rows;
        }
        if cursor != block.2 {
            return Err(invalid("contagem inválida no grupo"));
        }
        return Ok(());
    }
    decode_selected(&decoded, block.2, first_row..end_row, codes, visit)
}

fn compressed_frame<'a>(bytes: &'a [u8], block: &Block, column: usize) -> io::Result<&'a [u8]> {
    let offsets = block
        .3
        .get(column..=column + 1)
        .ok_or_else(|| invalid("offset ausente"))?;
    let base = block.3[0];
    let start = offsets[0]
        .checked_sub(base)
        .ok_or_else(|| invalid("offset inválido"))?;
    let end = offsets[1]
        .checked_sub(base)
        .ok_or_else(|| invalid("offset inválido"))?;
    bytes
        .get(start as usize..end as usize)
        .filter(|frame| frame.len() >= 4)
        .ok_or_else(|| invalid("frame inválido"))
}

fn frame_payload(bytes: &[u8], block: &Block, column: usize) -> io::Result<Vec<u8>> {
    let frame = compressed_frame(bytes, block, column)?;
    let len = u32::from_le_bytes(frame[..4].try_into().unwrap()) as usize;
    zstd::bulk::decompress(&frame[4..], len)
}

fn text_at(bytes: &[u8], block: &Block, column: usize, row: usize) -> io::Result<Option<String>> {
    if row >= block.2 {
        return Err(invalid("posição textual inválida"));
    }
    let decoded = frame_payload(bytes, block, column)?;
    if let Some(mut data) = decoded.strip_prefix(&[2]) {
        let count = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap()) as u32;
        let ids = take(&mut data, block.2 * 2)?;
        let id = number_at(ids, block.2, 2, row);
        if id == 0 {
            return Ok(None);
        }
        if id > count {
            return Err(invalid("ID fora do dicionário"));
        }
        let mut value = Vec::new();
        for _ in 0..id {
            let prefix = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap()) as usize;
            let length = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap()) as usize;
            if prefix > value.len() {
                return Err(invalid("prefixo inválido"));
            }
            value.truncate(prefix);
            value.extend_from_slice(take(&mut data, length)?);
        }
        return String::from_utf8(value)
            .map(Some)
            .map_err(|_| invalid("UTF-8 inválido"));
    }
    let mut value = None;
    decode_selected(&decoded, block.2, row..row + 1, &[], |index, text| {
        if index == row {
            value = text.map(str::to_owned);
        }
    })?;
    Ok(value)
}

fn match_rank(
    raw: &[u8],
    rows: usize,
    rank: u32,
    base: usize,
    matches: &mut Vec<usize>,
) -> io::Result<()> {
    let mut data = raw
        .strip_prefix(&[10])
        .ok_or_else(|| invalid("frame de raízes inválido"))?;
    let mut current = u32::from_le_bytes(take(&mut data, 4)?.try_into().unwrap());
    let deltas = take(&mut data, rows * 4)?;
    if !data.is_empty() {
        return Err(invalid("bytes excedentes nas posições de raízes"));
    }
    for i in 0..rows {
        current = current
            .checked_add(number_at(deltas, rows, 4, i))
            .ok_or_else(|| invalid("posição de raiz inválida"))?;
        match current.cmp(&rank) {
            std::cmp::Ordering::Less => {}
            std::cmp::Ordering::Equal => matches.push(base + i),
            std::cmp::Ordering::Greater => break,
        }
    }
    Ok(())
}

fn find_rank(bytes: &[u8], block: &Block, rank: u32) -> io::Result<Vec<usize>> {
    let decoded = frame_payload(bytes, block, 0)?;
    let mut matches = Vec::new();
    if let Some(mut raw) = decoded.strip_prefix(&[11]) {
        let mut cursor = 0;
        while !raw.is_empty() {
            let rows = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap()) as usize;
            let length = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap()) as usize;
            let data = take(&mut raw, length)?;
            match_rank(data, rows, rank, cursor, &mut matches)?;
            cursor += rows;
        }
        if cursor != block.2 {
            return Err(invalid("contagem inválida no grupo de raízes"));
        }
    } else {
        match_rank(&decoded, block.2, rank, 0, &mut matches)?;
    }
    Ok(matches)
}

fn decode_selected(
    decoded: &[u8],
    rows: usize,
    range: std::ops::Range<usize>,
    codes: &[String],
    mut visit: impl FnMut(usize, Option<&str>),
) -> io::Result<()> {
    if range.end > rows || range.start > range.end {
        return Err(invalid("intervalo de linhas inválido"));
    }
    let Some((&kind, mut data)) = decoded.split_first() else {
        return Err(invalid("coluna vazia"));
    };
    match kind {
        16 => {
            let counts = take(&mut data, rows)?;
            let start: usize = counts[..range.start]
                .iter()
                .map(|&n| if n == 255 { 0 } else { n as usize })
                .sum();
            take(&mut data, start * 2)?;
            for i in range {
                let n = counts[i];
                if n == 255 {
                    visit(i, None);
                    continue;
                }
                let mut text = String::with_capacity(usize::from(n) * 8);
                for j in 0..n {
                    let id = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap());
                    if j > 0 {
                        text.push(',');
                    }
                    text.push_str(
                        codes
                            .get(usize::from(id))
                            .ok_or_else(|| invalid("CNAE secundário fora do catálogo"))?,
                    );
                }
                visit(i, Some(&text));
            }
        }
        14 | 15 => {
            let width = if kind == 14 { 3 } else { 2 };
            let planes = take(&mut data, width * rows)?;
            let escape = if kind == 14 { 0xffffff } else { 0xffff };
            for i in range {
                let code = number_at(planes, rows, width, i);
                if code == escape {
                    let ordinal = (0..i)
                        .filter(|&j| number_at(planes, rows, width, j) == escape)
                        .count();
                    let mut literal = data;
                    take(&mut literal, ordinal * 8)?;
                    visit(i, Some(as_text(take(&mut literal, 8)?)?));
                } else if kind == 14 {
                    if code == 0 {
                        visit(i, Some(""));
                    } else {
                        visit(i, Some(&format!("#{code}")));
                    }
                } else if code == 0 {
                    visit(i, Some("00000000"));
                } else {
                    let days = code - 1;
                    visit(
                        i,
                        Some(&format!(
                            "{:04}{:02}{:02}",
                            1900 + days / 372,
                            1 + days % 372 / 31,
                            1 + days % 31
                        )),
                    );
                }
            }
        }
        1 if range.len() == 1 => {
            let lengths = take(&mut data, rows)?;
            let i = range.start;
            let len = lengths[i];
            if len == 255 {
                visit(i, None);
            } else {
                let offset = lengths[..i]
                    .iter()
                    .map(|&x| if x == 255 { 0 } else { x as usize })
                    .sum();
                take(&mut data, offset)?;
                visit(i, Some(as_text(take(&mut data, len as usize)?)?));
            }
        }
        4 | 5 if kind == 5 || data.len() == rows * 4 => {
            let width = if kind == 5 { 2 } else { 4 };
            let planes = take(&mut data, rows * width)?;
            for i in range {
                let value = number_at(planes, rows, width, i);
                let text = (value != 0).then(|| value.to_string());
                visit(i, text.as_deref());
            }
        }
        _ => decode_raw(decoded, rows, range, visit)?,
    }
    Ok(())
}

fn decode_raw(
    decoded: &[u8],
    rows: usize,
    range: std::ops::Range<usize>,
    mut visit: impl FnMut(usize, Option<&str>),
) -> io::Result<()> {
    // A largura legada 4 inclui os textos após os comprimentos.
    let global_id = decoded.first() == Some(&4) && decoded.len() == 1 + rows * 4;
    if decoded.first() == Some(&13) {
        let mut raw = &decoded[1..];
        let tags = take(&mut raw, rows)?;
        let count = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap()) as usize;
        let numbers = take(&mut raw, count * 4)?;
        let mut next = 0;
        for (position, tag) in tags.iter().copied().enumerate() {
            match tag {
                0 => {
                    let size = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap()) as usize;
                    visit(position, Some(as_text(take(&mut raw, size)?)?));
                }
                1 if next < count => {
                    if !range.contains(&position) {
                        next += 1;
                        continue;
                    }
                    let value = number_at(numbers, count, 4, next);
                    next += 1;
                    visit(position, Some(&format!("***{value:06}**")));
                }
                2 => visit(position, None),
                3 => visit(position, Some("")),
                _ => return Err(invalid("marcador de sócio inválido")),
            }
        }
        if next != count || !raw.is_empty() {
            return Err(invalid("frame de sócios inconsistente"));
        }
        return Ok(());
    }
    if decoded.first() == Some(&12) {
        let mut raw = &decoded[1..];
        let widths = take(&mut raw, rows)?;
        let count = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap()) as usize;
        let numbers = take(&mut raw, count * 4)?;
        let mut next = 0;
        for (position, width) in widths.iter().copied().enumerate() {
            match width {
                0 => visit(position, Some("")),
                1..=9 if next < count => {
                    if !range.contains(&position) {
                        next += 1;
                        continue;
                    }
                    let value = number_at(numbers, count, 4, next);
                    next += 1;
                    visit(
                        position,
                        Some(&format!("{value:0width$}", width = width as usize)),
                    );
                }
                254 => {
                    let size = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap()) as usize;
                    visit(position, Some(as_text(take(&mut raw, size)?)?));
                }
                255 => visit(position, None),
                _ => return Err(invalid("largura numérica inválida")),
            }
        }
        if next != count || !raw.is_empty() {
            return Err(invalid("frame numérico inconsistente"));
        }
        return Ok(());
    }
    if decoded.first() == Some(&10) {
        let mut raw = &decoded[1..];
        let mut rank = u32::from_le_bytes(take(&mut raw, 4)?.try_into().unwrap());
        let differences = take(&mut raw, rows * 4)?;
        for position in 0..rows {
            rank = rank
                .checked_add(number_at(differences, rows, 4, position))
                .ok_or_else(|| invalid("posição de raiz inválida"))?;
            visit(position, Some(&rank.to_string()));
        }
        if !raw.is_empty() {
            return Err(invalid("bytes excedentes no quadro de raízes"));
        }
        return Ok(());
    }
    if decoded.first() == Some(&8) {
        return decode_company_name(&decoded[1..], rows, range, visit);
    }
    if global_id || matches!(decoded.first(), Some(2 | 3 | 5 | 6 | 7)) {
        return decode_special(decoded, rows, visit);
    }
    let width = match decoded.first() {
        Some(1) => 1,
        Some(4) => 4,
        _ => return Err(invalid("largura inválida")),
    };
    let boundary = 1 + rows * width;
    let lengths = decoded
        .get(1..boundary)
        .ok_or_else(|| invalid("comprimentos truncados"))?;
    let mut payload = &decoded[boundary..];
    for (index, length) in lengths.chunks_exact(width).enumerate() {
        let size = if width == 1 {
            if length[0] == 255 {
                u32::MAX
            } else {
                u32::from(length[0])
            }
        } else {
            u32::from_le_bytes(length.try_into().unwrap())
        };
        if size == u32::MAX {
            visit(index, None);
        } else {
            let (value, remaining) = payload
                .split_at_checked(size as usize)
                .ok_or_else(|| invalid("valor truncado"))?;
            let string = std::str::from_utf8(value).map_err(|_| invalid("UTF-8 inválido"))?;
            visit(index, Some(string));
            payload = remaining;
        }
    }
    if !payload.is_empty() {
        return Err(invalid("bytes excedentes"));
    }
    Ok(())
}

fn take<'a>(bytes: &mut &'a [u8], count: usize) -> io::Result<&'a [u8]> {
    let (part, rest) = bytes
        .split_at_checked(count)
        .ok_or_else(|| invalid("frame truncado"))?;
    *bytes = rest;
    Ok(part)
}

fn number_at(planes: &[u8], rows: usize, width: usize, index: usize) -> u32 {
    let mut bytes = [0; 4];
    for plane in 0..width {
        bytes[plane] = planes[plane * rows + index];
    }
    u32::from_le_bytes(bytes)
}

fn as_text(bytes: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| invalid("UTF-8 inválido"))
}

fn decode_special(
    decoded: &[u8],
    rows: usize,
    mut visit: impl FnMut(usize, Option<&str>),
) -> io::Result<()> {
    let mut data = &decoded[1..];
    if decoded[0] == 2 {
        let count = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap());
        let ids = take(&mut data, rows * 2)?;
        let mut dictionary: Vec<Vec<u8>> = Vec::with_capacity(count as usize + 1);
        dictionary.push(Vec::new());
        for _ in 0..count {
            let prefix = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap()) as usize;
            let length = u16::from_le_bytes(take(&mut data, 2)?.try_into().unwrap()) as usize;
            let mut value = dictionary
                .last()
                .unwrap()
                .get(..prefix)
                .ok_or_else(|| invalid("prefixo inválido"))?
                .to_vec();
            value.extend_from_slice(take(&mut data, length)?);
            dictionary.push(value);
        }
        for index in 0..rows {
            let id = number_at(ids, rows, 2, index) as usize;
            let value = dictionary
                .get(id)
                .ok_or_else(|| invalid("ID fora do dicionário"))?;
            visit(index, if id == 0 { None } else { Some(as_text(value)?) });
        }
    } else {
        let width = if decoded[0] == 5 { 2 } else { 4 };
        let values = take(&mut data, rows * width)?;
        let mut literals = 0;
        let lengths = if decoded[0] == 7 {
            literals = u32::from_le_bytes(take(&mut data, 4)?.try_into().unwrap()) as usize;
            take(&mut data, literals * 4)?
        } else {
            &[]
        };
        let mut literal = 0;
        for index in 0..rows {
            let value = number_at(values, rows, width, index);
            if matches!(decoded[0], 6 | 7) {
                let text = match value {
                    0 => {
                        let size = if decoded[0] == 7 {
                            if literal >= literals {
                                return Err(invalid("literal sem comprimento"));
                            }
                            let size = number_at(lengths, literals, 4, literal);
                            literal += 1;
                            size
                        } else {
                            u32::from_le_bytes(take(&mut data, 4)?.try_into().unwrap())
                        };
                        Some(format!(":{}", as_text(take(&mut data, size as usize)?)?))
                    }
                    u32::MAX => None,
                    id => Some(id.to_string()),
                };
                visit(index, text.as_deref());
                continue;
            }
            if matches!(decoded[0], 4 | 5) {
                let text = (value != 0).then(|| value.to_string());
                visit(index, text.as_deref());
                continue;
            }
            let next = data
                .get(..2)
                .map(|bytes| u16::from_le_bytes(bytes.try_into().unwrap()) as usize);
            if next == Some(index) {
                take(&mut data, 2)?;
                let length = u32::from_le_bytes(take(&mut data, 4)?.try_into().unwrap());
                let text = if length == u32::MAX {
                    None
                } else {
                    Some(as_text(take(&mut data, length as usize)?)?)
                };
                visit(index, text);
            } else {
                let mut number = value;
                let mut digits = [b'0'; 7];
                for digit in digits.iter_mut().rev() {
                    *digit += (number % 10) as u8;
                    number /= 10;
                }
                if number != 0 {
                    return Err(invalid("CNAE fora da faixa"));
                }
                visit(index, Some(as_text(&digits)?));
            }
        }
        if literal != literals {
            return Err(invalid("comprimentos de literais excedentes"));
        }
    }
    if !data.is_empty() {
        return Err(invalid("bytes excedentes no frame"));
    }
    Ok(())
}

fn decode_company_name(
    mut bytes: &[u8],
    rows: usize,
    range: std::ops::Range<usize>,
    mut visit: impl FnMut(usize, Option<&str>),
) -> io::Result<()> {
    let tags = take(&mut bytes, rows)?;
    let lengths = take(&mut bytes, rows * 2)?;
    let cpf_count = tags.iter().filter(|&&tag| matches!(tag, 2 | 3)).count();
    let cpf = take(&mut bytes, cpf_count * 4)?;
    let mut cpf_index = 0;
    let mut encoded = String::new();
    for (index, &tag) in tags.iter().enumerate() {
        let length = number_at(lengths, rows, 2, index) as usize;
        let raw = take(&mut bytes, length)?;
        if !range.contains(&index) {
            cpf_index += usize::from(matches!(tag, 2 | 3));
            continue;
        }
        let literal = as_text(raw)?;
        encoded.clear();
        match tag {
            0 | 1 => encoded.push(char::from(b'0' + tag)),
            2 | 3 => {
                let number = number_at(cpf, cpf_count, 4, cpf_index);
                if number > 999_999_999 {
                    return Err(invalid("base de CPF inválida"));
                }
                cpf_index += 1;
                use std::fmt::Write;
                write!(encoded, "{}{number:09}", tag).unwrap();
            }
            4 if literal.is_empty() => {
                visit(index, None);
                continue;
            }
            _ => return Err(invalid("marcador de razão social inválido")),
        }
        encoded.push_str(literal);
        visit(index, Some(&encoded));
    }
    if !bytes.is_empty() {
        return Err(invalid("bytes excedentes na razão social"));
    }
    Ok(())
}

fn restore_company_name(root: &str, encoded: &str) -> io::Result<String> {
    let (tag, text) = encoded
        .split_at_checked(1)
        .ok_or_else(|| invalid("razão social inválida"))?;
    match tag {
        "0" => Ok(text.to_owned()),
        "1" if root.len() == 8 && root.is_ascii() => Ok(format!(
            "{}.{}.{} {text}",
            &root[..2],
            &root[2..5],
            &root[5..]
        )),
        "2" | "3" => {
            let (base, name) = text
                .split_at_checked(9)
                .filter(|(base, _)| base.bytes().all(|byte| byte.is_ascii_digit()))
                .ok_or_else(|| invalid("CPF inválido"))?;
            let digits = base.bytes().map(|digit| u32::from(digit - b'0'));
            let first = (digits
                .clone()
                .zip((2..=10).rev())
                .map(|(digit, factor)| digit * factor)
                .sum::<u32>()
                * 10
                % 11)
                % 10;
            let second = ((digits
                .zip((3..=11).rev())
                .map(|(digit, factor)| digit * factor)
                .sum::<u32>()
                + 2 * first)
                * 10
                % 11)
                % 10;
            if tag == "2" {
                Ok(format!("{name} {base}{first}{second}"))
            } else {
                Ok(format!(
                    "{name} {}.{}.{}-{first}{second}",
                    &base[..3],
                    &base[3..6],
                    &base[6..]
                ))
            }
        }
        _ => Err(invalid("marcador de razão social inválido")),
    }
}

fn read_block(file: &File, block: &Block) -> io::Result<Vec<u8>> {
    let start = *block
        .3
        .first()
        .ok_or_else(|| invalid("bloco sem colunas"))?;
    let size = block
        .3
        .last()
        .unwrap()
        .checked_sub(start)
        .ok_or_else(|| invalid("offset inválido"))?;
    let mut bytes = vec![0; size as usize];
    #[cfg(unix)]
    file.read_exact_at(&mut bytes, start)?;
    #[cfg(windows)]
    {
        let mut cursor = 0;
        while cursor < bytes.len() {
            match file.seek_read(&mut bytes[cursor..], start + cursor as u64) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(read) => cursor += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }
    Ok(bytes)
}

fn pair_at(bytes: &[u8], block: &Block, index: usize, first: usize) -> io::Result<[Value; 2]> {
    if index >= block.2 {
        return Err(invalid("ID geográfico fora do catálogo"));
    }
    let mut pair = [Value::Null, Value::Null];
    for (column, field) in pair.iter_mut().enumerate() {
        decode_range(
            bytes,
            block,
            first + column,
            index,
            index + 1,
            &[],
            |position, value| {
                if position == index {
                    *field = json!(value);
                }
            },
        )?;
    }
    Ok(pair)
}

pub fn cnpj_digits(root: &str, order: &str) -> io::Result<String> {
    if root.len() != 8
        || order.len() != 4
        || !root
            .bytes()
            .chain(order.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return Err(invalid("base numérica do CNPJ inválida"));
    }
    let mut first = 0;
    let mut second = 0;
    for (i, digit) in root.bytes().chain(order.bytes()).rev().enumerate() {
        let digit = usize::from(digit - b'0');
        first += digit * (2 + i % 8);
        second += digit * (2 + (i + 1) % 8);
    }
    let first = match first % 11 {
        0 | 1 => 0,
        rest => 11 - rest,
    };
    let second = match (second + 2 * first) % 11 {
        0 | 1 => 0,
        rest => 11 - rest,
    };
    Ok(format!("{first}{second}"))
}

impl Database {
    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        // The reader fetches explicit block ranges scattered across the archive.
        #[cfg(target_os = "linux")]
        unsafe {
            libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM);
        }
        let mut header = [0; 16];
        file.read_exact(&mut header)?;
        let offset = u64::from_le_bytes(header[8..].try_into().unwrap()) as usize;
        if &header[..8] == b"CNPJB003" {
            file.seek(SeekFrom::Start(offset as u64))?;
            let mut blob = Vec::new();
            file.read_to_end(&mut blob)?;
            return Self::open_binary(file, Arc::new(blob));
        }
        let compressed = &header[..8] == b"CNPJB002";
        if !compressed && &header[..8] != b"CNPJB001" {
            return Err(invalid("assinatura inválida"));
        }
        file.seek(SeekFrom::Start(u64::from_le_bytes(
            header[8..].try_into().unwrap(),
        )))?;
        let mut manifest = Vec::new();
        file.read_to_end(&mut manifest)?;
        if compressed {
            let length = manifest
                .get(..4)
                .ok_or_else(|| invalid("índice truncado"))?;
            let length = u32::from_le_bytes(length.try_into().unwrap()) as usize;
            manifest = zstd::bulk::decompress(&manifest[4..], length)?;
        }
        let tables = serde_json::from_slice(&manifest)?;
        Ok(Self { file, tables })
    }

    fn open_binary(file: File, blob: Arc<Vec<u8>>) -> io::Result<Self> {
        let length = blob.get(..4).ok_or_else(|| invalid("diretório truncado"))?;
        let length = u32::from_le_bytes(length.try_into().unwrap()) as usize;
        let entries: BTreeMap<String, (Vec<String>, usize, usize, usize)> = serde_json::from_slice(
            blob.get(4..4 + length)
                .ok_or_else(|| invalid("diretório truncado"))?,
        )?;
        let mut tables = BTreeMap::new();
        for (name, (columns, relative, count, width)) in entries {
            let start = (4 + length)
                .checked_add(relative)
                .ok_or_else(|| invalid("offset de índice inválido"))?;
            let end = width
                .checked_mul(4)
                .and_then(|n| n.checked_add(20))
                .and_then(|n| n.checked_mul(count))
                .and_then(|n| n.checked_add(start))
                .ok_or_else(|| invalid("tamanho de índice inválido"))?;
            if end > blob.len() {
                return Err(invalid("índice truncado"));
            }
            tables.insert(
                name,
                Table(
                    columns,
                    Blocks::Mapped {
                        map: blob.clone(),
                        start,
                        count,
                        width,
                    },
                ),
            );
        }
        Ok(Self { file, tables })
    }

    fn read_block(&self, block: &Block) -> io::Result<Vec<u8>> {
        read_block(&self.file, block)
    }

    fn root_rank(&self, root: &str) -> io::Result<Option<String>> {
        let Some(Table(_, blocks)) = self.tables.get("_raizes_bitmap") else {
            return Ok(Some(root.to_owned()));
        };
        let Ok(root_number) = root.parse::<usize>() else {
            return Ok(None);
        };
        let Some(block) = blocks.get(root_number / 65536) else {
            return Ok(None);
        };
        let bytes = self.read_block(&block)?;
        let length = bytes.get(..4).ok_or_else(|| invalid("bitmap truncado"))?;
        let length = u32::from_le_bytes(length.try_into().unwrap()) as usize;
        let bitmap = zstd::bulk::decompress(&bytes[4..], length)?;
        let bit = root_number % 65536;
        let (byte, offset) = (bit / 8, bit % 8);
        let value = *bitmap
            .get(byte)
            .ok_or_else(|| invalid("posição fora do bitmap"))?;
        if value & (1 << offset) == 0 {
            return Ok(None);
        }
        let prefix: usize = bitmap[..byte]
            .iter()
            .map(|value| value.count_ones() as usize)
            .sum();
        let mask = ((1u16 << (offset + 1)) - 1) as u8;
        let rank = block.2 + prefix + (value & mask).count_ones() as usize;
        Ok(Some(rank.to_string()))
    }

    fn lookup_raw(&self, key: &str, root_rank: Option<&str>) -> io::Result<Map<String, Value>> {
        let names = ["empresas", "estabelecimentos", "simples", "socios"];
        if self.tables.contains_key("_anexo") && root_rank.is_some() {
            return std::thread::scope(|scope| {
                let smaller = scope.spawn(|| -> io::Result<_> {
                    let mut data = Map::new();
                    for name in ["simples", "socios"] {
                        if self.tables.contains_key(name) {
                            data.insert(name.to_owned(), self.lookup_table(name, key, root_rank)?);
                        }
                    }
                    Ok(data)
                });
                let establishments = self.lookup_table("estabelecimentos", key, root_rank)?;
                let mut result = smaller
                    .join()
                    .map_err(|_| invalid("consulta das tabelas do anexo interrompida"))??;
                result.insert("estabelecimentos".to_owned(), establishments);
                Ok(result)
            });
        }
        let mut result = Map::new();
        for name in names {
            if self.tables.contains_key(name) {
                result.insert(name.to_owned(), self.lookup_table(name, key, root_rank)?);
            }
        }
        Ok(result)
    }

    fn lookup_table(&self, name: &str, key: &str, root_rank: Option<&str>) -> io::Result<Value> {
        let root = &key[..8];
        if name == "estabelecimentos"
            && key.len() >= 12
            && self.tables.contains_key("_dv_calculado")
        {
            let order = &key[8..12];
            if !root
                .bytes()
                .chain(order.bytes())
                .all(|byte| byte.is_ascii_digit())
            {
                return Ok(json!([]));
            }
            if key.len() == 14 && cnpj_digits(root, order)? != key[12..14] {
                return Ok(json!([]));
            }
        }

        let (Some(Table(columns, blocks)), Some(root_rank)) = (self.tables.get(name), root_rank)
        else {
            return Ok(json!([]));
        };
        let first = blocks.lower_bound(root);
        let mut rows = Vec::new();
        for block in (first..blocks.len())
            .filter_map(|i| blocks.get(i))
            .take_while(|block| block.0.as_str() <= root)
        {
            let bytes = self.read_block(&block)?;
            let mut indices = if self.tables.contains_key("_anexo")
                || self.tables.contains_key("_raizes_bitmap")
            {
                let rank = root_rank
                    .parse()
                    .map_err(|_| invalid("posição de raiz inválida"))?;
                find_rank(&bytes, &block, rank)?
            } else {
                let mut matches = Vec::new();
                decode(&bytes, &block, 0, |index, value| {
                    if value == Some(root_rank) {
                        matches.push(index);
                    }
                })?;
                matches
            };
            if name == "estabelecimentos" && key.len() >= 12 {
                for (column, expected) in [(1, &key[8..12]), (2, &key[12..])] {
                    if indices.is_empty()
                        || expected.is_empty()
                        || column == 2 && columns[column] != "cnpj_dv"
                    {
                        break;
                    }
                    let mut matching = Vec::new();
                    let first_row = indices.first().copied().unwrap_or(0);
                    let end_row = indices.last().map_or(0, |i| i + 1);
                    let mut candidates = indices.into_iter().peekable();
                    decode_range(
                        &bytes,
                        &block,
                        column,
                        first_row,
                        end_row,
                        &[],
                        |index, value| {
                            if candidates.peek() == Some(&index) {
                                candidates.next();
                                if value == Some(expected) {
                                    matching.push(index);
                                }
                            }
                        },
                    )?;
                    indices = matching;
                }
            }
            if indices.is_empty() {
                continue;
            }
            let mut matched = vec![Map::new(); indices.len()];
            for (column, field) in columns.iter().enumerate() {
                if column == 0 && field == "cnpj_basico" {
                    for row in &mut matched {
                        row.insert(field.clone(), json!(root));
                    }
                    continue;
                }
                if name == "estabelecimentos"
                    && column == 1
                    && field == "cnpj_ordem"
                    && key.len() >= 12
                {
                    for row in &mut matched {
                        row.insert(field.clone(), json!(&key[8..12]));
                    }
                    continue;
                }
                let mut selected = indices.iter().zip(&mut matched).peekable();
                decode_range(
                    &bytes,
                    &block,
                    column,
                    *indices.first().unwrap(),
                    indices.last().unwrap() + 1,
                    self.tables
                        .get("_lista_cnaes")
                        .map_or(&[], |t| t.0.as_slice()),
                    |index, value| {
                        if selected
                            .peek()
                            .is_some_and(|(position, _)| **position == index)
                        {
                            let (_, row) = selected.next().unwrap();
                            row.insert(field.clone(), json!(value));
                        }
                    },
                )?;
            }
            if name == "estabelecimentos" && self.tables.contains_key("_dv_calculado") {
                let mut reconstructed = Vec::with_capacity(matched.len());
                for mut row in matched {
                    let order = row
                        .get("cnpj_ordem")
                        .and_then(Value::as_str)
                        .ok_or_else(|| invalid("ordem do CNPJ ausente"))?;
                    let digits = cnpj_digits(root, order)?;
                    if key.len() < 14 || digits == key[12..14] {
                        row.insert("cnpj_dv".to_owned(), json!(digits));
                        reconstructed.push(row);
                    }
                }
                matched = reconstructed;
            }
            rows.extend(matched.into_iter().map(Value::Object));
        }
        Ok(Value::Array(rows))
    }

    fn resolve(
        &mut self,
        root: &str,
        mut result: Map<String, Value>,
        principal: Option<&Map<String, Value>>,
    ) -> io::Result<Map<String, Value>> {
        for (name, value) in &mut result {
            let rows = value
                .as_array_mut()
                .ok_or_else(|| invalid("tabela inválida"))?;
            for row in rows.iter_mut() {
                let row = row.as_object_mut().unwrap();
                if self.tables.contains_key("_cep_posicao") {
                    if let Some(code) = row
                        .get("cep")
                        .and_then(Value::as_str)
                        .and_then(|s| s.strip_prefix('#'))
                    {
                        let position = code
                            .parse::<usize>()
                            .ok()
                            .and_then(|n| n.checked_sub(1))
                            .ok_or_else(|| invalid("posição de CEP inválida"))?;
                        let block = self
                            .tables
                            .get("_catalogo_cep")
                            .and_then(|t| t.1.get(position / 8192))
                            .ok_or_else(|| invalid("CEP fora do catálogo"))?;
                        let cep = text_at(&self.read_block(&block)?, &block, 0, position % 8192)?;
                        row.insert("cep".to_owned(), json!(cep));
                    }
                }
                if name == "empresas" && self.tables.contains_key("_razao_derivada") {
                    if let Some(encoded) = row.get("razao_social").and_then(Value::as_str) {
                        row.insert(
                            "razao_social".to_owned(),
                            json!(restore_company_name(root, encoded)?),
                        );
                    }
                }
                for field in [
                    "logradouro",
                    "bairro",
                    "cnae_fiscal_principal",
                    "razao_social",
                    "nome_fantasia",
                ] {
                    let Some(Table(_, dictionary)) = self.tables.get(&format!("_{field}")) else {
                        continue;
                    };
                    let Some(id) = row.get(field).and_then(Value::as_str) else {
                        continue;
                    };
                    if matches!(field, "razao_social" | "nome_fantasia") {
                        if let Some(literal) = id.strip_prefix(':') {
                            row.insert(field.to_owned(), json!(literal));
                            continue;
                        }
                    }
                    if id == "4294967295" && matches!(field, "logradouro" | "bairro") {
                        let cep = row
                            .get("cep")
                            .and_then(Value::as_str)
                            .or_else(|| {
                                principal?
                                    .get("estabelecimentos")?
                                    .as_array()?
                                    .iter()
                                    .find(|entry| entry.get("cnpj_ordem") == row.get("cnpj_ordem"))?
                                    .get("cep")?
                                    .as_str()
                            })
                            .ok_or_else(|| invalid("CEP ausente para endereço inferido"))?;
                        let Table(_, catalog) = self
                            .tables
                            .get(&format!("_cep_{field}"))
                            .ok_or_else(|| invalid("catálogo de endereço ausente"))?;
                        let at = catalog.lower_bound(cep);
                        let block = catalog
                            .get(at)
                            .filter(|block| block.0.as_str() <= cep)
                            .ok_or_else(|| invalid("CEP fora do catálogo de endereço"))?;
                        let bytes = self.read_block(&block)?;
                        let mut position = None;
                        decode(&bytes, &block, 0, |index, value| {
                            if value == Some(cep) {
                                position = Some(index);
                            }
                        })?;
                        let position =
                            position.ok_or_else(|| invalid("CEP sem endereço padrão"))?;
                        row.insert(
                            field.to_owned(),
                            json!(text_at(&bytes, &block, 1, position)?),
                        );
                        continue;
                    }
                    let position = id
                        .parse::<usize>()
                        .ok()
                        .and_then(|id| id.checked_sub(1))
                        .ok_or_else(|| invalid("ID textual inválido"))?;
                    let block = dictionary
                        .get(position / 8192)
                        .ok_or_else(|| invalid("ID textual fora do dicionário"))?;
                    let bytes = self.read_block(&block)?;
                    row.insert(
                        field.to_owned(),
                        json!(text_at(&bytes, &block, 0, position % 8192)?),
                    );
                }
            }
            if name == "estabelecimentos" {
                for row in rows.iter_mut() {
                    let row = row.as_object_mut().unwrap();
                    if let Some(Table(_, blocks)) = self.tables.get("_ddd_inferido") {
                        let fields = ["ddd_1", "ddd_2", "ddd_fax"];
                        if fields
                            .iter()
                            .any(|field| row.get(*field).and_then(Value::as_str) == Some("\0"))
                        {
                            let cep = principal
                                .and_then(|data| data.get("estabelecimentos"))
                                .and_then(Value::as_array)
                                .and_then(|rows| {
                                    rows.iter().find(|entry| {
                                        entry.get("cnpj_ordem") == row.get("cnpj_ordem")
                                    })
                                })
                                .and_then(|entry| entry.get("cep"))
                                .and_then(Value::as_str)
                                .and_then(|cep| cep.get(..3))
                                .ok_or_else(|| invalid("CEP ausente para DDD inferido"))?;
                            let block = blocks
                                .get(0)
                                .ok_or_else(|| invalid("catálogo de DDD ausente"))?;
                            let bytes = self.read_block(&block)?;
                            let mut matched = None;
                            decode(&bytes, &block, 0, |i, value| {
                                if value == Some(cep) {
                                    matched = Some(i);
                                }
                            })?;
                            let matched = matched
                                .ok_or_else(|| invalid("prefixo fora do catálogo de DDD"))?;
                            let mut ddd = None;
                            decode(&bytes, &block, 1, |i, value| {
                                if i == matched {
                                    ddd = value.map(str::to_owned);
                                }
                            })?;
                            for field in fields {
                                if row.get(field).and_then(Value::as_str) == Some("\0") {
                                    row.insert(field.to_owned(), json!(ddd));
                                }
                            }
                        }
                    }
                    if self.tables.contains_key("_tipo_inferido")
                        && row.get("tipo_logradouro").and_then(Value::as_str) == Some("\0")
                    {
                        let street = row
                            .get("logradouro")
                            .and_then(Value::as_str)
                            .ok_or_else(|| invalid("logradouro ausente para inferir tipo"))?;
                        let kind = street.split(' ').next().unwrap();
                        row.insert("tipo_logradouro".to_owned(), json!(kind));
                    }
                    if let Some(domain) = row.remove("_email_dominio") {
                        if let Some(id) = domain.as_str() {
                            let position = id
                                .parse::<usize>()
                                .ok()
                                .and_then(|id| id.checked_sub(1))
                                .ok_or_else(|| invalid("ID de domínio inválido"))?;
                            let block = self
                                .tables
                                .get("_email_dominios")
                                .and_then(|table| table.1.get(position / 8192))
                                .ok_or_else(|| invalid("domínio fora do catálogo"))?;
                            let bytes = self.read_block(&block)?;
                            let domain = text_at(&bytes, &block, 0, position % 8192)?;
                            let user = row
                                .get("correio_eletronico")
                                .and_then(Value::as_str)
                                .ok_or_else(|| invalid("parte local de e-mail ausente"))?;
                            let domain = domain.ok_or_else(|| invalid("domínio ausente"))?;
                            row.insert(
                                "correio_eletronico".to_owned(),
                                json!(format!("{user}@{domain}")),
                            );
                        }
                    }
                    let pair = if let Some(id) = row.remove("_geo_id") {
                        let index = id
                            .as_str()
                            .and_then(|id| id.parse().ok())
                            .ok_or_else(|| invalid("ID geográfico inválido"))?;
                        let block = self
                            .tables
                            .get("_pares_geo")
                            .and_then(|table| table.1.get(0))
                            .ok_or_else(|| invalid("catálogo de pares ausente"))?;
                        pair_at(&self.read_block(&block)?, &block, index, 0)?
                    } else if let Some(exception) = row.remove("_geo_cep") {
                        if let Some(pair) = exception.as_str() {
                            serde_json::from_str(pair)?
                        } else {
                            let cep = row
                                .get("cep")
                                .and_then(Value::as_str)
                                .ok_or_else(|| invalid("CEP ausente"))?;
                            let blocks = &self
                                .tables
                                .get("_catalogo_cep")
                                .ok_or_else(|| invalid("catálogo de CEP ausente"))?
                                .1;
                            let index = blocks.lower_bound(cep);
                            let block = blocks
                                .get(index)
                                .filter(|block| block.0.as_str() <= cep)
                                .ok_or_else(|| invalid("CEP fora do catálogo"))?;
                            let bytes = self.read_block(&block)?;
                            let mut found = None;
                            decode(&bytes, &block, 0, |index, value| {
                                if value == Some(cep) {
                                    found = Some(index);
                                }
                            })?;
                            pair_at(
                                &bytes,
                                &block,
                                found.ok_or_else(|| invalid("CEP fora do catálogo"))?,
                                1,
                            )?
                        }
                    } else {
                        continue;
                    };
                    let [uf, municipio] = pair;
                    row.insert("uf".to_owned(), uf);
                    row.insert("municipio".to_owned(), municipio);
                }
            }
        }
        Ok(result)
    }
}

mod raizes;

fn normalize(input: &str) -> Result<String, Box<dyn std::error::Error>> {
    let key: String = input
        .chars()
        .filter(|character| !matches!(character, '.' | '/' | '-'))
        .collect();
    if !matches!(key.len(), 8 | 12 | 14) || !key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return Err("CNPJ inválido".into());
    }
    Ok(key.to_ascii_uppercase())
}

pub fn run(arguments: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let [path, keys @ ..] = arguments else {
        return Err("uso: cnpj-buscar PRINCIPAL [--anexo ANEXO] CNPJ [CNPJ ...]".into());
    };
    let mut keys = keys;
    let mut annex_path = None;
    if let [flag, path, rest @ ..] = keys {
        if flag == "--anexo" {
            annex_path = Some(path);
            keys = rest;
        }
    }
    if keys.is_empty() {
        return Err("informe ao menos um CNPJ".into());
    }
    if Path::new(path).is_dir() {
        if annex_path.is_some() {
            return Err("o diretório de raízes já contém o anexo".into());
        }
        return raizes::run(Path::new(path), keys);
    }
    let (mut db, mut annex) = if let Some(annex_path) = annex_path {
        std::thread::scope(|scope| -> io::Result<_> {
            let extra = scope.spawn(|| Database::open(Path::new(annex_path)));
            let primary = Database::open(Path::new(path))?;
            let extra = extra
                .join()
                .map_err(|_| invalid("abertura do anexo interrompida"))??;
            Ok((primary, Some(extra)))
        })?
    } else {
        (Database::open(Path::new(path))?, None)
    };
    if annex
        .as_ref()
        .is_some_and(|database| !database.tables.contains_key("_anexo"))
    {
        return Err(invalid("arquivo informado não é um anexo").into());
    }
    if db.tables.contains_key("_anexo") {
        return Err(invalid("o anexo deve ser consultado com o principal").into());
    }
    for input in keys {
        let key = normalize(input)?;
        let start = std::time::Instant::now();

        let root = &key[..8];
        let rank = db.root_rank(root)?;
        let (mut data, additional) = if let Some(annex) = annex.as_mut() {
            let (primary, extra) = std::thread::scope(|scope| -> io::Result<_> {
                let extra = scope.spawn(|| annex.lookup_raw(&key, rank.as_deref()));
                let primary = db.lookup_raw(&key, rank.as_deref())?;
                let primary = db.resolve(root, primary, None)?;
                let extra = extra
                    .join()
                    .map_err(|_| invalid("consulta do anexo interrompida"))??;
                Ok((primary, extra))
            })?;
            let extra = annex.resolve(root, extra, Some(&primary))?;
            (primary, Some(extra))
        } else {
            let primary = db.lookup_raw(&key, rank.as_deref())?;
            (db.resolve(root, primary, None)?, None)
        };
        if let Some(additional) = additional {
            for (table, rows) in &additional {
                if let Some(base) = data.get_mut(table).and_then(Value::as_array_mut) {
                    let extra = rows.as_array().unwrap();
                    if base.len() != extra.len() {
                        return Err(invalid("principal e anexo desalinhados").into());
                    }
                    for (base, extra) in base.iter_mut().zip(extra) {
                        base.as_object_mut()
                            .unwrap()
                            .extend(extra.as_object().unwrap().clone());
                    }
                } else {
                    data.insert(table.clone(), rows.clone());
                }
            }
        }
        println!(
            "{}",
            json!({"dados": data, "consulta_ms": start.elapsed().as_secs_f64() * 1000.0})
        );
    }
    Ok(())
}

#[cfg(test)]
mod conferir;
