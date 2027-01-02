"""Exercita o gerador e o leitor das duas organizações com dados sintéticos."""

import json
import subprocess
import tempfile
import unittest
from pathlib import Path

import pyarrow as pa
import pyarrow.parquet as pq


class RaizesTest(unittest.TestCase):
    def test_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp)
            output = source / "out"

            def write(name, **columns):
                pq.write_table(pa.table(columns), source / f"{name}.parquet")

            a, b = "00000001", "00000002"
            write("empresas", cnpj_basico=[a, b], razao_social=["A", "B"])
            write(
                "estabelecimentos",
                cnpj_basico=[a, a, b],
                cnpj_ordem=["0001", "0002", "0001"],
                cnpj_dv=["91", "72", "00"],
                identificador_matriz_filial=["2", "1", "1"],
            )
            write("estabelecimentos-anexo", bairro=["", None, "B" * 300])
            write("simples", cnpj_basico=[b], opcao_mei=["S"])
            write("socios", cnpj_basico=[a, a], nome_socio=["José", "Maria"])
            subprocess.run(
                [
                    "cargo",
                    "run",
                    "--quiet",
                    "--locked",
                    "--example",
                    "agrupar",
                    "--no-default-features",
                    "--features",
                    "buscar",
                    "--",
                    source,
                    output,
                ],
                check=True,
            )
            for layout in ("registro", "coluna"):
                directory = output / layout
                result = subprocess.check_output(
                    [
                        "cargo",
                        "run",
                        "--quiet",
                        "--locked",
                        "--no-default-features",
                        "--features",
                        "buscar",
                        "--bin",
                        "cnpj-buscar",
                        "--",
                        directory,
                        a,
                        a + "0002",
                        a + "000200",
                        b,
                        "99999999",
                    ]
                )
                root, branch, wrong, other, missing = [
                    json.loads(line)["dados"] for line in result.splitlines()
                ]
                self.assertEqual(
                    [e["bairro"] for e in root["estabelecimentos"]], ["", None]
                )
                self.assertEqual(
                    [e["nome_socio"] for e in branch["socios"]], ["José", "Maria"]
                )
                self.assertEqual(
                    branch["estabelecimentos"], [root["estabelecimentos"][1]]
                )
                self.assertFalse(wrong["estabelecimentos"])
                self.assertEqual(other["estabelecimentos"][0]["bairro"], "B" * 300)
                self.assertEqual(other["simples"][0]["opcao_mei"], "S")
                self.assertFalse(any(missing.values()))
