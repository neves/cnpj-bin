"""Otimiza o par compacto e redistribui os campos do Simples entre dois arquivos."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from otimizar import GROUP, finish, frames, groups, index, pack, roots, split, unpack

LIMIT = 2_000_000_000


def cep_dictionary(file, tables):
    blocks = tables["_catalogo_cep"][1]
    values = []
    for block in blocks:
        raw = unpack(frames(file, block)[0])
        n = block[2]
        if raw[: n + 1] != b"\x01" + b"\x08" * n or (block != blocks[-1] and n != 8192):
            raise ValueError("catálogo de CEP incompatível")
        values.append(np.frombuffer(raw, dtype="S8", offset=n + 1))
    catalog = np.concatenate(values)
    if not np.all(catalog[1:] > catalog[:-1]) or len(catalog) >= 0xFFFFFE:
        raise ValueError("catálogo de CEP inválido")
    return catalog


def encode_cep(raw, n, catalog):
    # 0 representa vazio. A última posição é reservada para CEPs literais.
    if raw[0] != 1:
        return raw
    widths = np.frombuffer(raw, "u1", n, 1)
    if not np.all((widths == 0) | (widths == 8)):
        return raw
    values = np.frombuffer(raw, "S8", offset=n + 1)
    pos = np.searchsorted(catalog, values)
    known = catalog[np.minimum(pos, len(catalog) - 1)] == values
    ids = np.zeros(n, dtype="<u4")
    ids[widths == 8] = np.where(known, pos + 1, 0xFFFFFF)
    planes = ids.view("u1").reshape(n, 4).T[:3].tobytes()
    return b"\x0e" + planes + values[~known].tobytes()


def encode_date(raw, n):
    # 372 posições por ano mantêm o calendário reversível sem normalizar datas.
    if raw[: n + 1] != b"\x01" + b"\x08" * n:
        return raw
    digits = np.frombuffer(raw, "u1", offset=n + 1).reshape(n, 8)
    if digits.min() < 48 or digits.max() > 57:
        return raw
    values = (digits - 48).astype("i4") @ np.array(
        [10000000, 1000000, 100000, 10000, 1000, 100, 10, 1], dtype="i4"
    )
    year = values // 10000
    month = values // 100 % 100
    day = values % 100
    codes = (year - 1900) * 372 + (month - 1) * 31 + day
    valid = (
        (year >= 1900)
        & (month >= 1)
        & (month <= 12)
        & (day >= 1)
        & (day <= 31)
        & (codes < 65535)
    )
    codes = np.where(values == 0, 0, np.where(valid, codes, 65535)).astype("<u2")
    return (
        b"\x0f"
        + codes.view("u1").reshape(n, 2).T.tobytes()
        + digits[codes == 65535].tobytes()
    )


class Writer:
    def __init__(self, file, tables):
        self.file = file
        self.file.write(bytes(16))
        self.tables = {name: (list(cols), []) for name, (cols, _) in tables.items()}

    def add(self, name, block, columns):
        offsets = [self.file.tell()]
        for frame in columns:
            if offsets[-1] + len(frame) >= LIMIT:
                raise ValueError("dados excedem 2 GB")
            self.file.write(frame)
            offsets.append(self.file.tell())
        self.tables[name][1].append((*block[:3], *offsets))

    def close(self):
        size = finish(self.file, self.tables)
        if size >= LIMIT:
            raise ValueError(f"índice excede o limite: {size}")
        print(self.file.name, size, flush=True)


def primary(source, output):
    with source.open("rb") as file, output.open("xb") as out:
        tables = index(file)
        catalog = cep_dictionary(file, tables)
        result = Writer(out, tables)
        result.tables["_cep_posicao"] = ([], [])
        fields = tables["estabelecimentos"][0]

        def convert(item):
            _, name, block = item
            columns = frames(file, block)
            if name == "estabelecimentos":
                for key in ("cep", "data_inicio_atividade", "data_situacao_cadastral"):
                    i = fields.index(key)
                    raw = unpack(columns[i])
                    encoded = (
                        encode_cep(raw, block[2], catalog)
                        if key == "cep"
                        else encode_date(raw, block[2])
                    )
                    if encoded != raw:
                        candidate = pack(encoded, 9)
                        if len(candidate) < len(columns[i]):
                            columns[i] = candidate
            return name, block, columns

        items = sorted(
            (b[3], name, b) for name, (_, blocks) in tables.items() for b in blocks
        )
        with ThreadPoolExecutor(4) as pool:
            for i in range(0, len(items), 64):
                for name, block, columns in pool.map(convert, items[i : i + 64]):
                    result.add(name, block, columns)
        result.close()


def encode_cnae(raw, n, dictionary):
    width = raw[0]
    if width not in (1, 4) or (width == 4 and len(raw) == 1 + 4 * n):
        return raw
    lengths = np.frombuffer(raw, dtype=f"<u{width}", count=n, offset=1).astype("i8")
    nulls = lengths == 2 ** (8 * width) - 1
    lengths[nulls] = 0
    counts = (lengths + 1) // 8
    if np.any((lengths != 0) & (lengths != 8 * counts - 1)) or counts.max() > 254:
        return raw
    payload = raw[1 + n * width :]
    digits = payload.replace(b",", b"")
    if len(digits) != 7 * counts.sum() or (digits and not digits.isdigit()):
        return raw
    codes = np.frombuffer(digits, dtype="S7")
    ids = np.searchsorted(dictionary, codes)
    if np.any(ids >= len(dictionary)) or not np.array_equal(dictionary[ids], codes):
        return raw
    # Confere também os separadores, inclusive nos limites entre listas.
    if len(payload):
        commas = np.flatnonzero(np.frombuffer(payload, dtype="u1") == 44)
        starts = np.repeat(lengths.cumsum() - lengths, counts)
        ends = (
            starts
            + (np.arange(len(ids)) - np.repeat(counts.cumsum() - counts, counts) + 1)
            * 8
            - 1
        )
        inside = np.ones(len(ids), dtype=bool)
        inside[counts.cumsum()[counts > 0] - 1] = False
        if not np.array_equal(commas, ends[inside]):
            return raw
    counts[nulls] = 255
    return b"\x10" + counts.astype("u1").tobytes() + ids.astype("<u2").tobytes()


def regroup(raw, field, dictionary):
    output = bytearray(b"\x0b")
    for n, part in groups(raw):
        data = part[8:]
        new = (
            encode_cnae(data, n, dictionary)
            if field == "cnae_fiscal_secundaria"
            else encode_date(data, n)
        )
        output.extend(GROUP.pack(n, len(new)))
        output.extend(new)
    return bytes(output)


def annex(source, output, dictionary):
    with source.open("rb") as file, output.open("xb") as out:
        tables = index(file)
        del tables["simples"]
        result = Writer(out, tables)
        result.tables["_lista_cnaes"] = ([s.decode() for s in dictionary], [])

        def convert(item):
            _, name, block = item
            columns = frames(file, block)
            if name in ("estabelecimentos", "socios"):
                field = (
                    "cnae_fiscal_secundaria"
                    if name == "estabelecimentos"
                    else "data_entrada_sociedade"
                )
                i = tables[name][0].index(field)
                raw = unpack(columns[i])
                encoded = regroup(raw, field, dictionary)
                if encoded != raw:
                    columns[i] = min(columns[i], pack(encoded, 9), key=len)
            return name, block, columns

        items = sorted(
            (b[3], name, b) for name, (_, blocks) in tables.items() for b in blocks
        )
        with ThreadPoolExecutor(4) as pool:
            for i in range(0, len(items), 16):
                for name, block, columns in pool.map(convert, items[i : i + 16]):
                    result.add(name, block, columns)
        result.close()


def exclusions(file, blocks):
    for block in blocks:
        columns = frames(file, block)
        for row in zip(*(groups(unpack(x)) for x in columns), strict=True):
            n = row[0][0]
            if any(n != count for count, _ in row):
                raise ValueError("grupos do Simples desalinhados")
            yield n, [part[8:] for _, part in row]


def combine(primary_path, annex_path, output):
    with (
        primary_path.open("rb") as file,
        annex_path.open("rb") as extra,
        output.open("xb") as out,
    ):
        tables = index(file)
        names, blocks = index(extra)["simples"]
        extra_rows = exclusions(extra, blocks)
        result = Writer(out, tables)
        result.tables["simples"][0].extend(names[1:])
        items = sorted(
            (b[3], name, b) for name, (_, blocks) in tables.items() for b in blocks
        )
        for _, name, block in items:
            columns = frames(file, block)
            if name == "simples":
                n, parts = next(extra_rows)
                if n != block[2] or parts[0] != unpack(columns[0]):
                    raise ValueError("raízes do Simples desalinhadas")
                columns.extend(pack(encode_date(raw, n), 9) for raw in parts[1:])
            result.add(name, block, columns)
        if next(extra_rows, None) is not None:
            raise ValueError("linhas excedentes do Simples")
        result.close()


def direct(source, principal, output):
    root_ids = roots(principal)
    with source.open("rb") as file, output.open("xb") as out:
        tables = index(file)
        result = Writer(out, tables)

        def convert(item):
            _, name, block = item
            columns = frames(file, block)
            if name not in ("estabelecimentos", "socios"):
                return [(name, block, columns)]
            # Um único grupo independente dispensa a moldura de grupos aninhada.
            return [
                (name, key, [pack(x[9:], 9) for x in parts])
                for key, parts in split(block, columns, 1, root_ids)
            ]

        items = sorted(
            (b[3], name, b) for name, (_, blocks) in tables.items() for b in blocks
        )
        items.sort(
            key=lambda item: (
                (0, item[2][0])
                if item[1] in ("estabelecimentos", "socios")
                else (1, b"")
            )
        )
        with ThreadPoolExecutor(4) as pool:
            for i in range(0, len(items), 24):
                for batch in pool.map(convert, items[i : i + 24]):
                    for name, block, columns in batch:
                        result.add(name, block, columns)
        result.close()


def generate(source, cnaes, output, variant):
    import tempfile

    import pyarrow.parquet as pq

    if output.exists() or output.is_symlink():
        raise FileExistsError(output)
    codes = sorted(pq.read_table(cnaes, columns=["codigo"]).column(0).to_pylist())
    if not 0 < len(codes) <= 65536 or any(
        len(v) != 7 or not v.isascii() or not v.isdigit() for v in codes
    ):
        raise ValueError("catálogo de CNAEs inválido")
    dictionary = np.array(codes, dtype="S7")
    with tempfile.TemporaryDirectory(dir=output.parent) as folder:
        work = Path(folder)
        final = work / "par"
        final.mkdir()
        primary(source / "principal.cnpj", work / "base.cnpj")
        combine(work / "base.cnpj", source / "anexo.cnpj", final / "principal.cnpj")
        (work / "base.cnpj").unlink()
        annex_source = source / ("anexo.cnpj" if variant == 65536 else "menor.cnpj")
        if variant == 8192:
            annex(annex_source, work / "grupos.cnpj", dictionary)
            direct(work / "grupos.cnpj", final / "principal.cnpj", final / "anexo.cnpj")
        else:
            annex(annex_source, final / "anexo.cnpj", dictionary)
        final.rename(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "origem", type=Path, help="diretório com o par compacto e menor.cnpj"
    )
    parser.add_argument("cnaes", type=Path, help="cnaes.parquet da mesma competência")
    parser.add_argument("destino", type=Path)
    parser.add_argument(
        "--linhas", type=int, choices=(8192, 32768, 65536), default=32768
    )
    args = parser.parse_args()
    generate(args.origem, args.cnaes, args.destino, args.linhas)
