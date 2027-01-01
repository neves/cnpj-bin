# cnpj-bin

O binário Rust `cnpj` consulta um CNPJ completo nos arquivos de uma competência do [neves/cnpj-parquet](https://github.com/neves/cnpj-parquet) e escreve um documento JSON na saída padrão.

## Instalação e uso

Requer mise para instalar o Rust estável e cerca de 5,6 GB em disco para os arquivos da competência 2026-12. Baixe todos os Parquets de um mesmo [release da fonte](https://github.com/neves/cnpj-parquet/releases). Com o GitHub CLI, por exemplo:

```sh
gh release download 2026-12 --repo neves/cnpj-parquet --pattern '*.parquet' --dir ./tmp/data
mise trust
mise install
mise cnpj 00.000.000/0001-91
```

A consulta é local. `CNPJ_DATA_PATH` aponta para o diretório dos Parquets e tem como padrão `./tmp/data`. Informe os 14 dígitos com ou sem pontuação, preservando os zeros à esquerda. A ordem e os dígitos verificadores precisam coincidir com o registro da fonte.

| Saída padrão | Código | Significado |
| --- | --- | --- |
| Objeto JSON | 0 | Estabelecimento encontrado |
| `null` | 1 | CNPJ ausente na competência |
| Vazia | 2 | Erro de entrada ou leitura, com diagnóstico na saída de erro |

O JSON inclui `cnpj`, os registros de `empresas`, `socios` e `simples` vinculados à raiz, e os `estabelecimentos` vinculados ao CNPJ completo. Cada estabelecimento inclui `cadastro` e `anexo`, unidos pela posição das linhas nos Parquets. `dominios` inclui as linhas das seis tabelas de descrição correspondentes aos códigos encontrados, incluindo CNAEs secundários. As colunas e os valores textuais da fonte são preservados, inclusive os campos vazios e os zeros à esquerda. Tabelas sem correspondência aparecem como listas vazias.

No terminal, o JSON usa indentação de dois espaços e cores para chaves, texto, números e literais. O campo `cnpj` aparece em ciano e no formato `00.000.000/0000-00`. Ao redirecionar a saída ou usar um pipe, o comando emite JSON puro com 14 dígitos no campo `cnpj`.

## Verificação

```sh
mise exec -- rustup component add llvm-tools-preview
mise exec -- cargo install cargo-llvm-cov --locked
mise exec -- cargo llvm-cov --locked --all-targets --fail-under-lines 100 --fail-under-functions 100
```
