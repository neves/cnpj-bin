# Benchmark de consulta CNPJ

Parquets da competência 2026-12, Intel Core i3-7100, SSD com Btrfs, Linux x86-64. Binários compilados com `cargo build --release --locked`. A linha de base da primeira rodada foi medida no commit `ffcfee8`.

Cada opção executou três rodadas com os mesmos nove CNPJs, distribuídos ao longo do Parquet de estabelecimentos. Para o cache frio, o script solicita ao Linux que descarte as páginas do executável e dos Parquets com `POSIX_FADV_DONTNEED`. O descarte é uma solicitação ao kernel e a residência das páginas não foi verificada. A consulta quente repete imediatamente o mesmo CNPJ em um novo processo. A latência inclui criação do processo, consulta e escrita do JSON em `/dev/null`. O RSS vem de `wait4`.

## Primeira rodada

| Opção | Cache | Média (ms) | Mediana (ms) | P95 (ms) | RSS de pico mediano (KiB) | Maior RSS (KiB) | Binário (bytes) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Linha de base | Frio | 806,3 | 808,5 | 930,8 | 27.540 | 28.468 | 2.606.032 |
| Linha de base | Quente | 677,0 | 694,4 | 786,4 | 27.544 | 28.576 | 2.606.032 |
| Estatísticas Parquet | Frio | 565,9 | 578,6 | 719,2 | 26.572 | 28.064 | 2.607.776 |
| Estatísticas Parquet | Quente | 523,1 | 542,8 | 637,7 | 26.780 | 28.068 | 2.607.776 |
| Estatísticas e leitura seletiva | Frio | 158,5 | 159,5 | 179,8 | 23.404 | 25.448 | 2.688.064 |
| Estatísticas e leitura seletiva | Quente | 116,0 | 113,1 | 134,5 | 23.400 | 25.460 | 2.688.064 |

A versão final usa os limites registrados nos metadados para eliminar grupos de linhas. Quando o Parquet não traz o limite inferior, ela lê a primeira raiz do grupo. Nos grupos candidatos, lê a coluna de raízes e usa a ordenação para encontrar o intervalo de interesse. As demais colunas e o anexo são lidos somente nas posições selecionadas.

## Segunda rodada

A leitura seletiva de `c92d47e` foi medida novamente como linha de base, com os mesmos Parquets, CNPJs e procedimento.

| Opção | Cache | Média (ms) | Mediana (ms) | P95 (ms) | RSS de pico mediano (KiB) | Maior RSS (KiB) | Binário (bytes) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Linha de base `c92d47e` | Frio | 155,0 | 157,1 | 176,3 | 23.328 | 25.328 | 2.688.064 |
| Linha de base `c92d47e` | Quente | 116,6 | 113,8 | 136,5 | 23.344 | 25.312 | 2.688.064 |
| Quatro threads, leitura por grupo | Frio | 114,1 | 113,7 | 140,6 | 45.820 | 51.908 | 2.745.824 |
| Quatro threads, leitura por grupo | Quente | 89,0 | 84,4 | 113,5 | 50.100 | 52.064 | 2.745.824 |
| Uma thread, leitura em lotes | Frio | 148,9 | 149,0 | 170,9 | 19.632 | 19.876 | 2.688.304 |
| Uma thread, leitura em lotes | Quente | 111,1 | 107,5 | 134,3 | 19.680 | 19.888 | 2.688.304 |
| Duas threads, leitura em lotes | Frio | 122,5 | 123,1 | 138,1 | 24.852 | 26.288 | 2.740.512 |
| Duas threads, leitura em lotes | Quente | 86,4 | 84,1 | 101,1 | 25.268 | 27.188 | 2.740.512 |

A versão escolhida lê a coluna de raízes em lotes de até 8.192 linhas e para ao ultrapassar a raiz solicitada. Depois de encontrar o estabelecimento, consulta empresas e Simples numa thread enquanto a principal lê o anexo e os sócios. Essa combinação teve o menor P95 nos dois regimes, com RSS mediano próximo ao da linha de base.

Para repetir a medição, use Python 3 em Linux e os Parquets da competência 2026-12.

```sh
mise exec -- cargo build --release --locked
python3 bench/medir.py target/release/cnpj
```
