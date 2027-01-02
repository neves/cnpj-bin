#!/usr/bin/env bash
set -euo pipefail
mes=${1:?informe a competência}
versao=${2:?informe a tag do par}
destino=${3:?informe a pasta}
[[ "$mes" =~ ^[0-9]{4}-(0[1-9]|1[0-2])$ ]] || { echo "Competência inválida" >&2; exit 2; }
[[ "$versao" =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || { echo "Tag inválida" >&2; exit 2; }

baixar() {
    local repo=$1 tag=$2 pasta=$3 arquivo sha dados tamanho
    shift 3
    mkdir -p "$pasta"
    dados=$(gh release view "$tag" --repo "$repo" --json assets)
    for arquivo in "$@"; do
        sha=$(jq -er --arg nome "$arquivo" '.assets[] | select(.name == $nome) | .digest' <<<"$dados")
        [[ "$sha" =~ ^sha256:[0-9a-f]{64}$ ]] || { echo "SHA-256 ausente para $arquivo" >&2; exit 1; }
        tamanho=$(jq -er --arg nome "$arquivo" '.assets[] | select(.name == $nome) | .size' <<<"$dados")
        if [[ "$arquivo" == *.cnpj ]] && (( tamanho >= 2000000000 )); then
            echo "$arquivo deve ter menos de 2 GB" >&2
            exit 1
        fi
        if [[ ! -f "$pasta/$arquivo" ]]; then
            gh release download "$tag" --repo "$repo" --pattern "$arquivo" --dir "$pasta"
        fi
        printf '%s  %s\n' "${sha#sha256:}" "$pasta/$arquivo" | sha256sum --check
    done
}

baixar "${GITHUB_REPOSITORY:-neves/cnpj-bin}" "$versao" "$destino/par" principal.cnpj anexo.cnpj
baixar neves/cnpj-parquet "$mes" "$destino/parquets" \
    {cnaes,empresas,estabelecimentos,estabelecimentos-anexo,motivos,municipios,naturezas,paises,qualificacoes,simples,socios}.parquet
