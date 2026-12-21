//! Nombre de la banda de radioaficionados para una frecuencia (plan de la Región 2).

const BANDS: &[(&str, u64, u64)] = &[
    ("2200 m", 135_700, 137_800),
    ("630 m", 472_000, 479_000),
    ("160 m", 1_800_000, 2_000_000),
    ("80 m", 3_500_000, 4_000_000),
    ("60 m", 5_250_000, 5_450_000),
    ("40 m", 7_000_000, 7_300_000),
    ("30 m", 10_100_000, 10_150_000),
    ("20 m", 14_000_000, 14_350_000),
    ("17 m", 18_068_000, 18_168_000),
    ("15 m", 21_000_000, 21_450_000),
    ("12 m", 24_890_000, 24_990_000),
    ("10 m", 28_000_000, 29_700_000),
    ("6 m", 50_000_000, 54_000_000),
    ("2 m", 144_000_000, 148_000_000),
    ("VHF marina", 156_000_000, 163_000_000),
    ("70 cm", 420_000_000, 450_000_000),
];

pub fn name(freq: u64) -> Option<&'static str> {
    BANDS
        .iter()
        .find(|(_, lo, hi)| (*lo..=*hi).contains(&freq))
        .map(|(n, _, _)| *n)
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_bands() {
        assert_eq!(super::name(14_074_000), Some("20 m"));
        assert_eq!(super::name(7_074_000), Some("40 m"));
        assert_eq!(super::name(100_000_000), None);
    }
}
