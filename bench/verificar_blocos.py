"""Verifica todos os blocos reempacotados contra o arquivo de origem."""

import argparse
from pathlib import Path

from otimizar import TABLES, frames, index, roots, split, unpack


def verify(source, candidate, principal=None, factor=None):
    root_ids = roots(principal) if factor else None
    with source.open("rb") as original, candidate.open("rb") as new:
        before, after = index(original), index(new)
        if before.keys() != after.keys():
            raise ValueError("tabelas divergentes")
        for name, (fields, blocks) in before.items():
            if fields != after[name][0]:
                raise ValueError(f"campos divergentes em {name}")
            actual = iter(after[name][1])
            for block in blocks:
                columns = frames(original, block)
                if factor and name in TABLES:
                    expected = split(block, columns, factor, root_ids)
                else:
                    expected = [(block[:3], map(unpack, columns))]
                for key, parts in expected:
                    other = next(actual, None)
                    if other is None or other[:3] != key:
                        raise ValueError(f"índice divergente em {name} {key}")
                    for col, (raw, frame) in enumerate(
                        zip(parts, frames(new, other), strict=True)
                    ):
                        if unpack(frame) != raw:
                            raise ValueError(
                                f"conteúdo divergente em {name} {key}, coluna {col}"
                            )
            if next(actual, None) is not None:
                raise ValueError(f"blocos excedentes em {name}")
            print(name, len(after[name][1]), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("origem", type=Path)
    parser.add_argument("candidato", type=Path)
    parser.add_argument("--principal", type=Path)
    parser.add_argument("--grupos", type=int, choices=range(1, 17))
    args = parser.parse_args()
    if args.grupos and not args.principal:
        parser.error("--grupos requer --principal")
    verify(args.origem, args.candidato, args.principal, args.grupos)
