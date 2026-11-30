//! Formato binario tipado "binc" de Celsys (`TrackActionMixer` / `TrackActionMixer2`).
//!
//! `"cmt " + versión("0100" floats | "0110" doubles) + "binc" | u32 crc | u32 n | n × (u8 len + utf8)`
//! (tabla de cadenas, las primeras entradas son los nombres de tipo) y después un árbol de nodos:
//! `u32 nombre, u32 tipo, valor(tipo), u32 nattrs, nattrs × (u32 clave, u32 valor), u32 nhijos, hijos`.
//! La versión `0110` antepone 12 bytes (tabla de saltos) a cada nodo. Los tipos se identifican por
//! NOMBRE (las posiciones de `Single`/`Double` cambian entre versiones).

use std::io::Read;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    None,
    Num(f64),
    Str(String),
    Nums(Vec<f64>),
    Strs(Vec<String>),
    /// Tipos vectoriales (Float2, Matrix44, …): se saltan sin interpretar.
    Opaque,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub val: Val,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
    pub fn num(&self) -> Option<f64> {
        match self.val {
            Val::Num(v) => Some(v),
            _ => None,
        }
    }
    fn find<'a>(&'a self, name: &str) -> Option<&'a Node> {
        if self.name == name {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(name))
    }
}

struct Rd<'a> {
    d: &'a [u8],
    p: usize,
    strings: Vec<String>,
    jump: bool,
    nodes: usize,
}

impl Rd<'_> {
    fn u32(&mut self) -> Option<u32> {
        let v = self.d.get(self.p..self.p + 4)?;
        self.p += 4;
        Some(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.d.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(s)
    }
    fn s(&self, i: u32) -> Option<String> {
        if i == u32::MAX {
            return Some(String::new());
        }
        self.strings.get(i as usize).cloned()
    }
    fn num(&mut self, ty: &str) -> Option<f64> {
        Some(match ty {
            "Byte" => self.take(1)?[0] as f64,
            "SByte" => self.take(1)?[0] as i8 as f64,
            "UInt16" => u16::from_le_bytes(self.take(2)?.try_into().ok()?) as f64,
            "Int16" => i16::from_le_bytes(self.take(2)?.try_into().ok()?) as f64,
            "UInt32" => u32::from_le_bytes(self.take(4)?.try_into().ok()?) as f64,
            "Int32" => i32::from_le_bytes(self.take(4)?.try_into().ok()?) as f64,
            "Single" => f32::from_le_bytes(self.take(4)?.try_into().ok()?) as f64,
            "Double" => f64::from_le_bytes(self.take(8)?.try_into().ok()?),
            _ => return None,
        })
    }
    fn vec_bytes(ty: &str) -> Option<usize> {
        Some(match ty {
            "Float2" => 8,
            "Float3" => 12,
            "Quat" => 16,
            "Matrix44" => 64,
            "Double2" => 16,
            "Double3" => 24,
            _ => return None,
        })
    }

    fn node(&mut self, depth: u32) -> Option<Node> {
        self.nodes += 1;
        if depth > 48 || self.nodes > 2_000_000 {
            return None;
        }
        if self.jump {
            self.take(12)?;
        }
        let name = self.u32().and_then(|i| self.s(i))?;
        let ty_i = self.u32()?;
        let ty = self.strings.get(ty_i as usize)?.clone();
        let val = if ty == "null" {
            Val::None
        } else if ty == "String" {
            let i = self.u32()?;
            Val::Str(self.s(i)?)
        } else if let Some(arr) = ty.strip_suffix("[]") {
            let cnt = self.u32()? as usize;
            if arr == "String" {
                if cnt > self.d.len() / 4 {
                    return None;
                }
                let mut v = Vec::with_capacity(cnt);
                for _ in 0..cnt {
                    let i = self.u32()?;
                    v.push(self.s(i)?);
                }
                Val::Strs(v)
            } else if matches!(arr, "Byte" | "SByte" | "UInt16" | "Int16" | "UInt32" | "Int32" | "Single" | "Double") {
                if cnt > self.d.len() {
                    return None;
                }
                let mut v = Vec::with_capacity(cnt);
                for _ in 0..cnt {
                    v.push(self.num(arr)?);
                }
                Val::Nums(v)
            } else {
                let w = Self::vec_bytes(arr)?;
                self.take(cnt.checked_mul(w)?)?;
                Val::Opaque
            }
        } else if let Some(w) = Self::vec_bytes(&ty) {
            self.take(w)?;
            Val::Opaque
        } else {
            Val::Num(self.num(&ty)?)
        };
        let na = self.u32()? as usize;
        if na > 4096 {
            return None;
        }
        let mut attrs = Vec::with_capacity(na);
        for _ in 0..na {
            let k = self.u32().and_then(|i| self.s(i))?;
            let v = self.u32().and_then(|i| self.s(i))?;
            attrs.push((k, v));
        }
        let nc = self.u32()? as usize;
        if nc > 1_000_000 {
            return None;
        }
        let mut children = Vec::with_capacity(nc.min(64));
        for _ in 0..nc {
            children.push(self.node(depth + 1)?);
        }
        Some(Node { name, val, attrs, children })
    }
}

/// Analiza un documento binc ya descomprimido.
pub fn parse(d: &[u8]) -> Result<Node, String> {
    if d.len() < 20 || &d[..4] != b"cmt " || &d[8..12] != b"binc" {
        return Err("no es un documento binc".into());
    }
    let jump = match &d[4..8] {
        b"0100" => false,
        b"0110" => true,
        v => return Err(format!("versión binc no soportada: {}", String::from_utf8_lossy(v))),
    };
    let n = u32::from_le_bytes([d[16], d[17], d[18], d[19]]) as usize;
    if n > 1_000_000 {
        return Err("tabla de cadenas inválida".into());
    }
    let mut p = 20usize;
    let mut strings = Vec::with_capacity(n);
    for _ in 0..n {
        let l = *d.get(p).ok_or("tabla de cadenas truncada")? as usize;
        let s = d.get(p + 1..p + 1 + l).ok_or("tabla de cadenas truncada")?;
        strings.push(String::from_utf8_lossy(s).into_owned());
        p += 1 + l;
    }
    let mut rd = Rd { d, p, strings, jump, nodes: 0 };
    rd.node(0).ok_or_else(|| "árbol binc corrupto".to_string())
}

/// Descomprime un dato externo de pista (`u32 LE longitud | zlib`) y lo analiza.
pub fn parse_mixer(chunk: &[u8]) -> Result<Node, String> {
    // El zlib empieza tras `u32 LE tamaño`; se tolera un prefijo mayor buscando la cabecera 0x78.
    let start = if chunk.len() > 6 && chunk[4] == 0x78 {
        4
    } else {
        (0..chunk.len().min(64).saturating_sub(1)).find(|&i| chunk[i] == 0x78 && matches!(chunk[i + 1], 0x01 | 0x5e | 0x9c | 0xda)).ok_or("sin flujo zlib en la pista")?
    };
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(&chunk[start..])
        .take(256 << 20)
        .read_to_end(&mut out)
        .map_err(|e| format!("zlib de pista: {e}"))?;
    parse(&out)
}

/// Claves de exposición de una pista de cels (`ImageCelName`).
#[derive(Clone, Debug, Default)]
pub struct CelCurve {
    pub time_start: f64,
    pub time_end: f64,
    pub time_rate: f64,
    pub motion_start: f64,
    /// `(tiempo de movimiento, valor, nombre del cel)` ordenadas por tiempo.
    pub keys: Vec<(f64, f64, String)>,
}

fn clip_pair(n: &Node, name: &str) -> Option<(f64, f64, f64)> {
    let c = n.child(name)?;
    Some((c.child("Start")?.num()?, c.child("End")?.num()?, c.child("Rate")?.num()?))
}

/// Extrae la curva `ImageCelName` de un mixer ya analizado.
pub fn cel_curve(root: &Node) -> Option<CelCurve> {
    let clip = root.find("ActionNodeClip")?;
    let (ts, te, tr) = clip_pair(clip, "TimeClip")?;
    let (ms, _, _) = clip_pair(clip, "MotionClip").unwrap_or((ts, te, tr));
    let anim = clip.find("AnimInfo")?;
    let curve = anim.children.iter().find(|c| c.name == "FCurve" && c.attr("Type") == Some("ImageCelName"))?;
    let frames = match &curve.child("Frame")?.val {
        Val::Nums(v) => v.clone(),
        _ => return None,
    };
    let values = match curve.child("Value").map(|n| &n.val) {
        Some(Val::Nums(v)) => v.clone(),
        _ => vec![-1.0; frames.len()],
    };
    let tags = match curve.child("Tag").map(|n| &n.val) {
        Some(Val::Strs(v)) => v.clone(),
        _ => Vec::new(),
    };
    let mut keys: Vec<(f64, f64, String)> =
        frames.iter().enumerate().map(|(i, &f)| (f, values.get(i).copied().unwrap_or(-1.0), tags.get(i).cloned().unwrap_or_default())).collect();
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(CelCurve { time_start: ts, time_end: te, time_rate: tr, motion_start: ms, keys })
}

#[cfg(test)]
pub(crate) mod synth {
    //! Escritor mínimo de binc para pruebas.
    pub fn build(version: &[u8; 4], cel_keys: &[(f64, f64, &str)], time: (f64, f64, f64), motion: (f64, f64, f64)) -> Vec<u8> {
        let double = version == b"0110";
        let mut strs: Vec<String> = Vec::new();
        let mut id = |s: &str, strs: &mut Vec<String>| -> u32 {
            if let Some(i) = strs.iter().position(|x| x == s) {
                return i as u32;
            }
            strs.push(s.to_string());
            (strs.len() - 1) as u32
        };
        for t in ["null", "Byte", "SByte", "UInt16", "Int16", "UInt32", "Int32", "Single", "Double", "String"] {
            id(t, &mut strs);
        }
        let ty_arr = if double { "Double[]" } else { "Single[]" };
        let ty_num = if double { "Double" } else { "Single" };
        struct W<'a> {
            out: Vec<u8>,
            jump: bool,
            strs: &'a mut Vec<String>,
        }
        impl W<'_> {
            fn s(&mut self, s: &str) -> u32 {
                if let Some(i) = self.strs.iter().position(|x| x == s) {
                    return i as u32;
                }
                self.strs.push(s.to_string());
                (self.strs.len() - 1) as u32
            }
            fn u(&mut self, v: u32) {
                self.out.extend(v.to_le_bytes());
            }
            fn num(&mut self, v: f64, ty: &str) {
                if ty == "Double" {
                    self.out.extend(v.to_le_bytes());
                } else {
                    self.out.extend((v as f32).to_le_bytes());
                }
            }
            fn head(&mut self, name: &str, ty: &str) {
                if self.jump {
                    self.out.extend([0u8; 12]);
                }
                let (n, t) = (self.s(name), self.s(ty));
                self.u(n);
                self.u(t);
            }
            fn attrs(&mut self, a: &[(&str, &str)]) {
                self.u(a.len() as u32);
                for (k, v) in a {
                    let (k, v) = (self.s(k), self.s(v));
                    self.u(k);
                    self.u(v);
                }
            }
            fn container(&mut self, name: &str, a: &[(&str, &str)], nchildren: u32) {
                self.head(name, "null");
                self.attrs(a);
                self.u(nchildren);
            }
            fn leaf_num(&mut self, name: &str, v: f64, ty: &str) {
                self.head(name, ty);
                self.num(v, ty);
                self.u(0);
                self.u(0);
            }
            fn leaf_arr(&mut self, name: &str, v: &[f64], ty_arr: &str, ty: &str) {
                self.head(name, ty_arr);
                self.u(v.len() as u32);
                for x in v {
                    self.num(*x, ty);
                }
                self.u(0);
                self.u(0);
            }
            fn leaf_strs(&mut self, name: &str, v: &[&str]) {
                self.head(name, "String[]");
                self.u(v.len() as u32);
                for x in v {
                    let i = self.s(x);
                    self.u(i);
                }
                self.u(0);
                self.u(0);
            }
        }
        id("String[]", &mut strs);
        id(ty_arr, &mut strs);
        let mut w = W { out: Vec::new(), jump: double, strs: &mut strs };
        w.container("celsysdocument", &[("version", "1.0.0")], 1);
        w.container("ActionNodeClip", &[("Name", "")], 3);
        for (n, (a, b, c)) in [("TimeClip", time), ("MotionClip", motion)] {
            w.container(n, &[], 3);
            w.leaf_num("Start", a, "Double");
            w.leaf_num("End", b, "Double");
            w.leaf_num("Rate", c, "Double");
        }
        w.container("AnimInfo", &[], 1);
        w.container("FCurve", &[("Type", "ImageCelName")], 3);
        let f: Vec<f64> = cel_keys.iter().map(|k| k.0).collect();
        let v: Vec<f64> = cel_keys.iter().map(|k| k.1).collect();
        let t: Vec<&str> = cel_keys.iter().map(|k| k.2).collect();
        w.leaf_arr("Frame", &f, ty_arr, ty_num);
        w.leaf_arr("Value", &v, ty_arr, ty_num);
        w.leaf_strs("Tag", &t);
        let body = std::mem::take(&mut w.out);
        let mut d = b"cmt ".to_vec();
        d.extend(version);
        d.extend(b"binc");
        d.extend(0u32.to_le_bytes());
        d.extend((strs.len() as u32).to_le_bytes());
        for s in &strs {
            d.push(s.len() as u8);
            d.extend(s.as_bytes());
        }
        d.extend(body);
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(version: &[u8; 4]) {
        let keys = [(10.0, 1.0, "2"), (12.5, 2.0, "3"), (20.0, 0.0, "1")];
        let d = synth::build(version, &keys, (2.5, 752.5, 60.0), (10.0, 760.0, 60.0));
        let root = parse(&d).expect("binc");
        let c = cel_curve(&root).expect("curva");
        assert_eq!((c.time_start, c.time_end, c.time_rate, c.motion_start), (2.5, 752.5, 60.0, 10.0));
        assert_eq!(c.keys.len(), 3);
        assert_eq!(c.keys[1], (12.5, 2.0, "3".to_string()));
    }

    #[test]
    fn parses_both_versions() {
        check(b"0100");
        check(b"0110");
    }

    #[test]
    fn rejects_truncated() {
        let d = synth::build(b"0100", &[(1.0, 0.0, "a")], (0.0, 1.0, 60.0), (0.0, 1.0, 60.0));
        assert!(parse(&d[..d.len() - 9]).is_err());
        assert!(parse(b"junk").is_err());
    }
}
