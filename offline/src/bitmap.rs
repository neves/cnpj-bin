// Decoder CNPJMIX1 reutilizado de neves/cnpj-cli.
#[cfg(not(feature = "layout-aleatorio"))]
static BASE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cnpj.bitmap"));

#[cfg(feature = "layout-aleatorio")]
#[repr(align(4096))]
struct Aligned([u8; include_bytes!(concat!(env!("OUT_DIR"), "/cnpj.bitmap")).len()]);

#[cfg(feature = "layout-aleatorio")]
static BITMAP_PAGES: Aligned = Aligned(*include_bytes!(concat!(env!("OUT_DIR"), "/cnpj.bitmap")));

#[cfg(feature = "layout-aleatorio")]
static BASE: &[u8] = &BITMAP_PAGES.0;

pub fn configure() {
    #[cfg(all(feature = "layout-aleatorio", unix))]
    unsafe {
        libc::madvise(
            BASE.as_ptr().cast_mut().cast(),
            BASE.len(),
            libc::MADV_RANDOM,
        );
    }
}

struct Codec<'a> {
    lo: u32,
    hi: u32,
    x: u32,
    dados: &'a [u8],

    freq: [[u32; 2]; 128],
}
impl Codec<'_> {
    fn byte(&mut self) {
        self.x = (self.x << 8) | self.dados[0] as u32;
        self.dados = &self.dados[1..];
        self.lo <<= 8;
        self.hi = (self.hi << 8) | 255;
    }
    fn bit(&mut self, i: usize) -> bool {
        let [a, c] = self.freq[i];
        let m = self.lo + (((self.hi - self.lo) as u64 * a as u64) / (a + c) as u64) as u32;
        let v = self.x > m;
        if v {
            self.lo = m + 1
        } else {
            self.hi = m
        }
        self.freq[i][v as usize] += 2;
        let limite = 512;
        if a + c >= limite {
            self.freq[i] = self.freq[i].map(|k| (k + 1) / 2)
        }
        while self.lo >> 24 == self.hi >> 24 {
            self.byte()
        }
        v
    }
}
fn soma(mut n: usize) -> usize {
    let mut s = 0;
    while n > 0 {
        s += [0, 2, 4, 6, 8, 1, 3, 5, 7, 9][n % 10] + n / 10 % 10;
        n /= 100
    }
    s
}
fn bloco(c: &mut Codec, ini: usize, fim: usize, alvo: usize, ordem: usize, modo: usize) -> u8 {
    let mut anterior = 0;
    let mut digito = 0;
    for r in ini..fim {
        if r % 10 == 0 {
            digito = (100 - soma(r / 10000 * 10) - soma(r / 10 % 1000)) % 10;
        }
        let especial = (digito == r % 10) as usize;
        let ctx = if modo % 2 == 0 { 0 } else { anterior };
        let tem = c.bit(especial * 4 + ctx);
        let mut estado = 0;
        if tem {
            estado = 2 - c.bit(8 + ctx) as usize;
        }
        anterior = estado;
        let mut resposta = if ordem <= 1 { estado } else { 0 };
        let mut o = 1;
        let mut prev = estado;
        let mut k = 0;
        while c.bit(if k == 0 {
            12 + estado
        } else {
            16 + estado * 12 + prev * 4 + k.min(4) - 1
        }) {
            let mut n = 0;
            while c.bit(52 + n + (k != 0) as usize * 16) {
                n += 1
            }
            let mut gap = 1;
            for j in (0..n).rev() {
                gap = 2 * gap + c.bit(84 + j) as usize
            }
            o += gap;
            prev = 2 - c.bit(100 + estado * 9 + prev * 3 + k.min(2)) as usize;

            if ordem == o || (ordem == 0 && resposta != 1) {
                resposta = prev
            }
            k += 1;
        }
        if r == alvo {
            return resposta as u8;
        }
    }
    0
}

pub fn consulta(r: usize, o: usize) -> u8 {
    let i = r / 10000;
    let entrada = |j: usize| {
        let p = 24 + j * 6 + 2;
        u32::from_le_bytes(BASE[p..p + 4].try_into().unwrap()) as usize
    };
    let info = entrada(i);
    let p = info & 0xffffff;
    let fim = if i == 9999 {
        BASE.len()
    } else {
        entrada(i + 1) & 0xffffff
    };
    let mut c = Codec {
        lo: 0,
        hi: u32::MAX,
        x: u32::from_be_bytes(BASE[p..p + 4].try_into().unwrap()),
        dados: &BASE[p + 4..fim],
        freq: [[1; 2]; 128],
    };
    bloco(
        &mut c,
        i * 10000,
        r + 1,
        r,
        o,
        BASE[16 + 4 * (info >> 24)] as usize & 7,
    )
}
pub fn dv(mut chave: u64) -> u64 {
    let (mut a, mut b) = (0, 0);
    for i in 0..12 {
        let d = chave % 10;
        chave /= 10;
        a += d * (2 + i % 8);
        b += d * (2 + (i + 1) % 8);
    }
    let x = (11 - a % 11) % 11 % 10;
    x * 10 + (11 - (b + 2 * x) % 11) % 11 % 10
}
