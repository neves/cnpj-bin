#!/usr/bin/env bash
set -euo pipefail
mes=${1:?informe a competência}
[[ "$mes" =~ ^[0-9]{4}-(0[1-9]|1[0-2])$ ]] || { echo "Competência inválida" >&2; exit 2; }
mkdir -p entrada
if [[ "$mes" == 2026-12 ]]; then
    gh release download 0.0.1 --repo neves/cnpj-bin --pattern cnpj-verificar --dir entrada
    python3 ci/bitmap.py entrada/cnpj-verificar entrada/cnpj.bitmap
    rm entrada/cnpj-verificar
    sha=fbfe2c35ca45232795a3c7aea0313c6b690bb3a474eb96fdd31db9ec527fe7dc
else
    if [[ -z "${CNPJ_BITMAP_TOKEN:-}" ]]; then
        echo "Defina CNPJ_BITMAP_TOKEN com acesso de leitura ao repositório privado neves/cnpj-bitmap." >&2
        exit 1
    fi
    export GH_TOKEN="$CNPJ_BITMAP_TOKEN"
    sha=$(gh api "repos/neves/cnpj-bitmap/releases/tags/$mes" --jq '.assets[] | select(.name == "cnpj.bitmap") | .digest // ""')
    sha=${sha#sha256:}
    [[ "$sha" =~ ^[0-9a-f]{64}$ ]] || { echo "Release sem SHA-256 do bitmap" >&2; exit 1; }
    gh release download "$mes" --repo neves/cnpj-bitmap --pattern cnpj.bitmap --dir entrada
fi
printf '%s  entrada/cnpj.bitmap\n' "$sha" | sha256sum --check
printf '%s\n' "$sha" > entrada/sha256.txt
