pub fn number(s: &str) -> f32 {
    s.parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .unwrap_or_default()
        .clamp(-1e10, 1e10)
}
pub fn rgb(s: &str) -> Option<u32> {
    let hex = s.trim_start_matches('#');
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}
pub fn length(s: &str) -> f32 {
    let s = s.trim();
    for (unit, factor) in [
        ("pt", 1.),
        ("in", 72.),
        ("cm", 72. / 2.54),
        ("mm", 72. / 25.4),
        ("px", 0.75),
        ("pc", 12.),
    ] {
        if let Some(value) = s.strip_suffix(unit) {
            return number(value) * factor;
        }
    }
    number(s)
}
