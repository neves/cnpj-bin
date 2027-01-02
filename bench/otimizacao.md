# Compressão e tamanho dos blocos CNPJB003

O reempacotador usa Python 3.12, NumPy e PyArrow em Linux. O leitor Rust permanece igual. Use o bitmap de raízes do principal da mesma competência do anexo. O programa recusa destinos existentes. Durante a geração, o arquivo recebe o sufixo `.partial`.

A ferramenta testa níveis Zstd em até três amostras por coluna. O custo soma o tamanho comprimido, em bytes, e a mediana do tempo de CPU de cinco descompressões, com peso de um byte por 20 ns. Essa escolha é uma heurística e pode variar por máquina. Quando os blocos não são subdivididos, cada quadro conserva a menor representação entre a original e a candidata.

No anexo, `--grupos 8` reúne até oito grupos de 8.192 linhas por bloco de estabelecimentos, Simples e sócios. Os limites do índice vêm das posições das raízes no bitmap do principal. A mesma raiz pode aparecer em blocos consecutivos. Os catálogos mantêm a estrutura original.

## Reprodução

Na raiz do repositório, com os originais em `tmp/` e o Parquet de estabelecimentos em `tmp/data/`, use um diretório novo para as saídas. O teste de todas as variantes gera cerca de 10 GB de arquivos adicionais.

```sh
cargo build --release --locked --bin cnpj
d=tmp/experimento
mkdir -p "$d"
python3 bench/otimizar.py tmp/principal.cnpj "$d/principal.cnpj"
python3 bench/otimizar.py tmp/anexo.cnpj "$d/intermediario.cnpj" \
  --principal tmp/principal.cnpj --grupos 8 --niveis 9 12 15 --threads 3
python3 bench/otimizar.py "$d/intermediario.cnpj" "$d/anexo.cnpj" \
  --tabelas simples --niveis 16
python3 bench/verificar_blocos.py tmp/principal.cnpj "$d/principal.cnpj"
python3 bench/verificar_blocos.py tmp/anexo.cnpj "$d/anexo.cnpj" \
  --principal tmp/principal.cnpj --grupos 8

python3 bench/otimizar.py tmp/anexo.cnpj "$d/menor.cnpj" \
  --principal tmp/principal.cnpj --grupos 4
python3 bench/otimizar.py tmp/anexo.cnpj "$d/por-raiz.cnpj" --so-reordenar
python3 bench/comparar.py target/release/cnpj tmp/data/estabelecimentos.parquet --frio \
  --par original tmp/principal.cnpj tmp/anexo.cnpj \
  --par por-raiz tmp/principal.cnpj "$d/por-raiz.cnpj" \
  --par principal "$d/principal.cnpj" tmp/anexo.cnpj \
  --par 65k "$d/principal.cnpj" "$d/anexo.cnpj" \
  --par 32k "$d/principal.cnpj" "$d/menor.cnpj"
```

O verificador compara os limites, as contagens e os bytes descomprimidos de todas as colunas. O benchmark sorteia uma linha em cada um de 200 grupos distintos do Parquet, alterna a ordem das variantes e exige igualdade do objeto JSON `dados`. Cada consulta abre um novo processo e inclui o custo de produzir e capturar a saída. A primeira execução solicita descarte das páginas dos dois arquivos de dados com `POSIX_FADV_DONTNEED`. O kernel pode manter páginas residentes. As duas repetições imediatas medem o cache quente. O executável permanece em cache.

A variante por raiz altera apenas a ordem física dos blocos do anexo original. As variantes de 65.536 e 32.768 linhas usam o mesmo principal otimizado, mas níveis de compressão diferentes no anexo. A comparação entre elas mede o efeito combinado dessas escolhas.

## Resultado local de 2026-12

Linux x86-64, Intel Core i3-7100, executável de referência compilado a partir de `e65c626`. As 3.000 consultas retornaram dados iguais entre variantes. Tempos em milissegundos, com 200 consultas frias e 400 quentes por configuração.

| Variante | Principal (bytes) | Anexo (bytes) | Mediana fria | P95 frio | Mediana quente | P95 quente |
|---|---:|---:|---:|---:|---:|---:|
| Original | 1.994.986.556 | 1.985.043.586 | 32,85 | 38,75 | 17,56 | 25,57 |
| Anexo por raiz | 1.994.986.556 | 1.985.043.586 | 31,65 | 40,15 | 17,64 | 25,10 |
| Só principal recomprimido | 1.910.038.793 | 1.985.043.586 | 26,86 | 33,92 | 17,53 | 24,88 |
| Anexo de 65.536 linhas | 1.910.038.793 | 1.973.866.681 | 18,87 | 22,82 | 11,43 | 16,12 |
| Anexo de 32.768 linhas | 1.910.038.793 | 2.049.509.016 | 16,57 | 18,39 | 8,80 | 11,74 |

A opção de 65.536 linhas reduz os dois arquivos e economiza 96.124.668 bytes no total. A de 32.768 linhas é mais rápida, mas o anexo ultrapassa 2 GB decimais. A reordenação isolada por raiz teve pouco efeito na mediana quente e aumentou o P95 frio nesta execução. O teste não avalia uma mudança para registros individuais por empresa.
