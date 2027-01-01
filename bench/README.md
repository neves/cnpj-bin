# Benchmark de consulta CNPJ

Parquets da competência 2026-12, Intel Core i3-7100, SSD com Btrfs, Linux x86-64. Binários compilados com `cargo build --release --locked`. A linha de base foi medida antes das alterações, no commit `ffcfee8`.

Cada opção executou três rodadas com os mesmos nove CNPJs, distribuídos ao longo do Parquet de estabelecimentos. Para o cache frio, o script solicita ao Linux que descarte as páginas do executável e dos Parquets com `POSIX_FADV_DONTNEED`. O descarte é uma solicitação ao kernel e a residência das páginas não foi verificada. A consulta quente repete imediatamente o mesmo CNPJ em um novo processo. A latência inclui criação do processo, consulta e escrita do JSON em `/dev/null`. O RSS vem de `wait4`.

| Opção | Cache | Média (ms) | Mediana (ms) | P95 (ms) | RSS de pico mediano (KiB) | Maior RSS (KiB) | Binário (bytes) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Linha de base | Frio | 806,3 | 808,5 | 930,8 | 27.540 | 28.468 | 2.606.032 |
| Linha de base | Quente | 677,0 | 694,4 | 786,4 | 27.544 | 28.576 | 2.606.032 |
| Estatísticas Parquet | Frio | 565,9 | 578,6 | 719,2 | 26.572 | 28.064 | 2.607.776 |
| Estatísticas Parquet | Quente | 523,1 | 542,8 | 637,7 | 26.780 | 28.068 | 2.607.776 |
| Estatísticas e leitura seletiva | Frio | 158,5 | 159,5 | 179,8 | 23.404 | 25.448 | 2.688.064 |
| Estatísticas e leitura seletiva | Quente | 116,0 | 113,1 | 134,5 | 23.400 | 25.460 | 2.688.064 |

A versão final usa os limites registrados nos metadados para eliminar grupos de linhas. Quando o Parquet não traz o limite inferior, ela lê a primeira raiz do grupo. Nos grupos candidatos, lê a coluna de raízes e usa a ordenação para encontrar o intervalo de interesse. As demais colunas e o anexo são lidos somente nas posições selecionadas.

Para repetir a medição, use Python 3 em Linux e os Parquets da competência 2026-12.

```sh
mise exec -- cargo build --release --locked
python3 bench/medir.py target/release/cnpj
```
