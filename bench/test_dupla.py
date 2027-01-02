"""Casos de borda dos códigos do par de arquivos."""

import io
import unittest
from unittest.mock import patch

import dupla
import numpy as np


class DuplaTest(unittest.TestCase):
    def test_dates(self):
        raw = b"\x01" + bytes([8]) * 4 + b"00000000190001012024022918990101"
        data = dupla.encode_date(raw, 4)
        self.assertEqual(data[0], 15)
        codes = np.frombuffer(data, "u1", 8, 1).reshape(2, 4)
        self.assertEqual(
            (codes[0] + 256 * codes[1].astype(int)).tolist(),
            [0, 1, 124 * 372 + 31 + 29, 65535],
        )
        self.assertEqual(data[9:], b"18990101")
        self.assertEqual(dupla.encode_date(b"\x01\x00", 1), b"\x01\x00")

    def test_cep(self):
        data = dupla.encode_cep(
            b"\x01\x08\x00\x081234567887654321", 3, np.array([b"12345678"], dtype="S8")
        )
        self.assertEqual(data, b"\x0e\x01\0\xff\0\0\xff\0\0\xff87654321")

    def test_cnae(self):
        dictionary = np.array([b"1234567", b"7654321"], dtype="S7")
        data = dupla.encode_cnae(b"\x01\x0f\0\xff7654321,1234567", 3, dictionary)
        self.assertEqual(data, b"\x10\x02\0\xff\x01\0\0\0")
        for value in (b"7654321;1234567", b"9999999", b"765432,11234567"):
            raw = b"\x01" + bytes([len(value)]) + value
            self.assertEqual(dupla.encode_cnae(raw, 1, dictionary), raw)

    def test_strict_limit(self):
        with patch.object(dupla, "LIMIT", 20):
            writer = dupla.Writer(io.BytesIO(), {"x": (["a"], [])})
            with self.assertRaises(ValueError):
                writer.add("x", (b"", b"", 1), [b"1234"])
            with self.assertRaises(ValueError):
                writer.close()
