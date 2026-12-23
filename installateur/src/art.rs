//! Icônes de l'installateur, dessinées en dégradé.
use crate::gfx::*;

type Pt = (f32, f32);

/// Points d'une courbe de Bézier.
fn curve(a: Pt, b: Pt, c: Pt, d: Pt) -> Vec<Pt> {
    (0..=28)
        .map(|i| {
            let t = i as f32 / 28.0;
            let u = 1.0 - t;
            let (p, q, r, s) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            (p * a.0 + q * b.0 + r * c.0 + s * d.0, p * a.1 + q * b.1 + r * c.1 + s * d.1)
        })
        .collect()
}

const BLU: C = rgb(0x3FA0FF);

pub fn bolt(p: &P, m: Pt, s: f32) {
    let v = [(0.62, 0.0), (0.12, 0.56), (0.46, 0.58), (0.34, 1.0), (0.9, 0.4), (0.54, 0.39)].map(|q: Pt| (m.0 + (q.0 - 0.5) * s, m.1 + (q.1 - 0.5) * s));
    p.poly_grad(&v, None, (m.0, m.1 - s / 2.0), (m.0, m.1 + s / 2.0), rgb(0xA63BFF), rgb(0x6A35FF));
}

pub fn feather(p: &P, m: Pt, s: f32) {
    let at = |x: f32, y: f32| (m.0 + (x - 0.5) * s, m.1 + (y - 0.5) * s);
    let mut v = curve(at(0.98, 0.02), at(0.62, 0.02), at(0.18, 0.3), at(0.2, 0.74));
    v.push(at(0.29, 0.79));
    v.extend(curve(at(0.29, 0.79), at(0.72, 0.8), at(0.98, 0.42), at(0.98, 0.02)));
    p.poly_grad(&v, None, at(0.9, 0.0), at(0.2, 0.9), rgb(0x56B4FF), rgb(0x2E7BF0));
    p.line(at(0.03, 0.98), at(0.3, 0.68), s * 0.055, BLU);
    p.line(at(0.3, 0.68), at(0.72, 0.28), s * 0.04, rgba(0x081230, 0.85));
    p.line(at(0.42, 0.56), at(0.66, 0.56), s * 0.03, rgba(0x081230, 0.6));
    p.line(at(0.55, 0.44), at(0.55, 0.24), s * 0.03, rgba(0x081230, 0.6));
}

pub fn gem(p: &P, m: Pt, s: f32) {
    let at = |x: f32, y: f32| (m.0 + (x - 0.5) * s, m.1 + (y - 0.5) * s);
    let (a, b, c, d, e) = (at(0.22, 0.12), at(0.78, 0.12), at(1.0, 0.4), at(0.5, 0.94), at(0.0, 0.4));
    let (f, g, t) = (at(0.32, 0.4), at(0.68, 0.4), at(0.5, 0.12));
    let w = s * 0.055;
    for path in [vec![a, b, c, d, e, a], vec![e, c], vec![a, f, d], vec![b, g, d], vec![f, t, g]] {
        p.poly_grad(&path, Some(w), at(0.0, 0.0), at(1.0, 1.0), rgb(0x23C8F5), rgb(0x2FA0FF));
    }
}

pub fn download(p: &P, m: Pt, s: f32, c: C) {
    let at = |x: f32, y: f32| (m.0 + (x - 0.5) * s, m.1 + (y - 0.5) * s);
    let w = s * 0.095;
    p.line(at(0.5, 0.06), at(0.5, 0.62), w, c);
    p.poly_line(&[at(0.27, 0.42), at(0.5, 0.65), at(0.73, 0.42)], w, c);
    p.poly_line(&[at(0.06, 0.7), at(0.06, 0.92), at(0.94, 0.92), at(0.94, 0.7)], w, c);
}

pub fn folder(p: &P, m: Pt, s: f32) {
    let at = |x: f32, y: f32| (m.0 + (x - 0.5) * s, m.1 + (y - 0.5) * s);
    let v = [at(0.06, 0.82), at(0.04, 0.2), at(0.1, 0.13), at(0.36, 0.13), at(0.47, 0.28), at(0.9, 0.28), at(0.96, 0.34), at(0.94, 0.82), at(0.88, 0.87), at(0.12, 0.87), at(0.06, 0.82)];
    p.poly_grad(&v, Some(s * 0.075), at(0.0, 0.0), at(1.0, 1.0), rgb(0x4F9BFF), rgb(0x7A6BFF));
}
