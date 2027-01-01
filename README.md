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

A consulta é local. `CNPJ_DATA_PATH` aponta para o diretório dos Parquets e tem como padrão `./tmp/data`. Informe 8, 12 ou 14 dígitos, com ou sem pontuação, preservando os zeros à esquerda.

- **8 dígitos** (`00.000.000`) consultam a raiz e retornam todos os seus estabelecimentos.
- **12 dígitos** (`00.000.000/0001`) consultam a raiz e a ordem.
- **14 dígitos** (`00.000.000/0001-91`) consultam a raiz, a ordem e o DV.

| Saída padrão | Código | Significado |
| --- | --- | --- |
| Objeto JSON | 0 | Estabelecimento encontrado |
| `null` | 1 | CNPJ ausente na competência |
| Vazia | 2 | Erro de entrada ou leitura, com diagnóstico na saída de erro |

O JSON inclui `cnpj`, os registros de `empresas`, `socios` e `simples` vinculados à raiz, e os `estabelecimentos` que correspondem aos dígitos informados. Cada estabelecimento reúne as colunas dos dois Parquets em grupos de `endereco`, `contato`, `atividade_economica` e `situacao`. Os identificadores e o nome fantasia ficam no nível do estabelecimento. `dominios` inclui as linhas das seis tabelas de descrição correspondentes aos códigos encontrados, incluindo CNAEs secundários. Os textos têm os espaços nas extremidades removidos e os e-mails ficam em minúsculas. Datas são exibidas em `YYYY-MM-DD`. Campos vazios e datas `00000000` viram `null`. As opções do Simples e do MEI são booleanos. Códigos, DDDs e números de endereço que contêm apenas um inteiro são números JSON. `capital_social` é um número decimal. CNPJ, CPF, CEP e números de telefone preservam os zeros à esquerda. Cada telefone e fax reúne `ddd` e `numero`. Tabelas sem correspondência aparecem como listas vazias. O último campo do resultado é `elapsed`, o tempo da consulta em milissegundos inteiros antes de formatar a saída.

Cada estabelecimento inclui seu CNPJ completo formatado. O campo `cnpj` no topo mostra esse mesmo CNPJ quando há um único CNPJ distinto no resultado. Quando há vários, mostra a raiz formatada. No terminal, o JSON usa indentação de dois espaços e realce de sintaxe, com o CNPJ do topo em ciano. Em pipes e redirecionamentos, o JSON é compacto e sem cores.

## Verificação

```sh
mise exec -- rustup component add llvm-tools-preview
mise exec -- cargo install cargo-llvm-cov --locked
mise exec -- cargo llvm-cov --locked --all-targets --fail-under-regions 100 --fail-under-lines 100 --fail-under-functions 100
```
