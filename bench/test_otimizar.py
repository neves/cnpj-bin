"""Testes de reempacotamento com arquivos CNPJB003 mínimos."""

import tempfile
import unittest
from pathlib import Path

from otimizar import GROUP, U32, build, finish, index, pack
from verificar_blocos import verify


def archive(path, name, fields, key, payloads):
    with path.open("wb") as out:
        out.write(bytes(16))
        offsets = [out.tell()]
        for payload in payloads:
            out.write(pack(payload, 1))
            offsets.append(out.tell())
        tables = {name: (fields, [(*key, *offsets)])}
        if name == "socios":
            tables["_anexo"] = ([], [])
        finish(out, tables)


def grouped(*parts):
    return b"\x0b" + b"".join(
        GROUP.pack(rows, len(data)) + data for rows, data in parts
    )


class RepackTest(unittest.TestCase):
    def test_partial_group_and_repeated_root(self):
        with tempfile.TemporaryDirectory() as tmp:
            principal, annex, result, core = [
                Path(tmp) / f"{n}.cnpj"
                for n in ("principal", "anexo", "result", "core")
            ]
            archive(principal, "_raizes_bitmap", [], (b"", b"", 0), [bytes([0b10101])])
            build(principal, core, None, None, [1, 3], 1)
            verify(principal, core)
            # As raízes 0, 2, 2, 4 deixam a raiz 2 em dois blocos.
            ranks = grouped(
                (2, b"\x0a" + U32.pack(0) + bytes([1, 1]) + bytes(6)),
                (1, b"\x0a" + U32.pack(1) + U32.pack(1)),
                (1, b"\x0a" + U32.pack(2) + U32.pack(1)),
            )
            names = grouped(
                (2, b"\x01\x01\x01AB"), (1, b"\x01\x01C"), (1, b"\x01\x01D")
            )
            archive(
                annex,
                "socios",
                ["cnpj_basico", "nome_socio"],
                (b"00000000", b"00000004", 4),
                [ranks, names],
            )
            build(annex, result, core, 1, [1, 3], 2)
            verify(annex, result, core, 1)
            with result.open("rb") as file:
                blocks = index(file)["socios"][1]
            self.assertEqual(
                [b[:3] for b in blocks],
                [
                    (b"00000000", b"00000002", 2),
                    (b"00000002", b"00000002", 1),
                    (b"00000004", b"00000004", 1),
                ],
            )
            with self.assertRaises(FileExistsError):
                build(annex, result, core, 1, [1], 1)
            with self.assertRaises(ValueError):
                verify(annex, result, core, 2)
