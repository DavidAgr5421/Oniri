//! Reglas del documento (estilo Clip Studio Paint): lineal, simetría, perspectiva (1/2/3 puntos de
//! fuga), líneas paralelas, líneas radiales y círculo concéntrico.
//!
//! Aquí vive solo la geometría pura (sin UI): almacenamiento, ajuste magnético ("Ajustar a regla")
//! y copias simétricas. Todas las coordenadas están en píxeles de documento.
//! La UI y los ganchos del trazo están en `ui/tool_ruler.rs`.
use eframe::egui::{pos2, vec2, Pos2, Vec2};

/// Distancia máxima (px de documento) a la que una regla lineal captura el inicio del trazo.
pub const LINEAR_CAPTURE: f32 = 48.0;
/// Movimiento mínimo (px) antes de decidir hacia qué guía de perspectiva se bloquea el trazo.
const LOCK_MIN_DIST: f32 = 2.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RulerKind {
    Linear,
    Symmetry,
    Perspective,
    Parallel,
    Radial,
    Circle,
}

impl RulerKind {
    pub const ALL: [RulerKind; 6] = [
        RulerKind::Linear,
        RulerKind::Symmetry,
        RulerKind::Perspective,
        RulerKind::Parallel,
        RulerKind::Radial,
        RulerKind::Circle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            RulerKind::Linear => "Regla lineal",
            RulerKind::Symmetry => "Regla de simetría",
            RulerKind::Perspective => "Regla de perspectiva",
            RulerKind::Parallel => "Líneas paralelas",
            RulerKind::Radial => "Líneas radiales",
            RulerKind::Circle => "Círculo concéntrico",
        }
    }

    /// ¿Esta regla ajusta (proyecta) el trazo? La simetría no, solo duplica.
    pub fn snaps(self) -> bool {
        self != RulerKind::Symmetry
    }
}

/// Una regla. La interpretación de `pts` depende de `kind`:
/// - Linear: `[a, b]`
/// - Symmetry: `[centro, punta del eje]` (el ángulo del eje es la dirección centro → punta)
/// - Perspective: puntos de fuga (1..=3)
/// - Parallel: `[origen, punta de dirección]`
/// - Radial / Circle: `[centro]`
#[derive(Clone, Debug)]
pub struct Ruler {
    pub kind: RulerKind,
    pub enabled: bool,
    pub pts: Vec<Pos2>,
    /// Simetría: número de líneas (copias totales).
    pub lines: u32,
    /// Simetría: con "simetría de línea" las copias alternan reflexión; si no, solo rotación.
    pub mirror: bool,
    /// Perspectiva: dibuja una rejilla densa de guías.
    pub grid: bool,
}

impl Ruler {
    pub fn new(kind: RulerKind, pts: Vec<Pos2>) -> Self {
        Self { kind, enabled: true, pts, lines: 2, mirror: true, grid: false }
    }

    /// Dirección normalizada de `pts[1] - pts[0]` (Symmetry / Parallel / Linear).
    pub fn dir(&self) -> Vec2 {
        if self.pts.len() >= 2 {
            normalize(self.pts[1] - self.pts[0], vec2(1.0, 0.0))
        } else {
            vec2(1.0, 0.0)
        }
    }

    /// Puntos arrastrables. El último de Linear es el asa central (mueve toda la regla).
    pub fn handles(&self) -> Vec<Pos2> {
        let mut h = self.pts.clone();
        if self.kind == RulerKind::Linear && self.pts.len() == 2 {
            h.push(self.pts[0].lerp(self.pts[1], 0.5));
        }
        h
    }

    /// Mueve el asa `i` a `p`. Algunas asas desplazan toda la regla.
    pub fn move_handle(&mut self, i: usize, p: Pos2) {
        let translate_all = match self.kind {
            RulerKind::Linear => i == 2,
            RulerKind::Symmetry | RulerKind::Parallel => i == 0,
            _ => false,
        };
        if translate_all {
            let old = if self.kind == RulerKind::Linear { self.pts[0].lerp(self.pts[1], 0.5) } else { self.pts[0] };
            let d = p - old;
            for q in &mut self.pts {
                *q += d;
            }
        } else if i < self.pts.len() {
            self.pts[i] = p;
        }
    }

    /// Copias simétricas de `p` (la primera es el propio punto). Solo para `Symmetry`.
    pub fn symmetric_points(&self, p: Pos2) -> Vec<Pos2> {
        match self.sym_cfg() {
            Some(c) => c.points(p),
            None => vec![p],
        }
    }

    pub fn sym_cfg(&self) -> Option<SymCfg> {
        if self.kind != RulerKind::Symmetry || !self.enabled || self.pts.len() < 2 {
            return None;
        }
        let d = self.dir();
        Some(SymCfg { center: self.pts[0], angle: d.y.atan2(d.x), lines: self.lines.clamp(2, 16), mirror: self.mirror })
    }
}

/// Configuración copiable de simetría (para usarla sin prestar el documento).
#[derive(Clone, Copy, Debug)]
pub struct SymCfg {
    pub center: Pos2,
    /// Radianes.
    pub angle: f32,
    pub lines: u32,
    pub mirror: bool,
}

impl SymCfg {
    /// Todas las copias (incluida la original en la posición 0).
    /// - Con simetría de línea y N par: grupo diedral de N elementos (N/2 rotaciones + N/2 reflexiones).
    /// - En otro caso: N rotaciones de 2π/N.
    pub fn points(&self, p: Pos2) -> Vec<Pos2> {
        let n = self.lines.clamp(2, 16);
        let r = p - self.center;
        let rot = |a: f32| {
            let (s, c) = a.sin_cos();
            self.center + vec2(r.x * c - r.y * s, r.x * s + r.y * c)
        };
        let refl = |axis: f32| {
            let (s, c) = (2.0 * axis).sin_cos();
            self.center + vec2(r.x * c + r.y * s, r.x * s - r.y * c)
        };
        let tau = std::f32::consts::TAU;
        let mut out = Vec::with_capacity(n as usize);
        if self.mirror && n % 2 == 0 {
            let half = n / 2;
            for k in 0..half {
                out.push(rot(k as f32 * tau / half as f32));
            }
            for k in 0..half {
                out.push(refl(self.angle + k as f32 * tau / n as f32));
            }
        } else {
            for k in 0..n {
                out.push(rot(k as f32 * tau / n as f32));
            }
        }
        // La rotación 0 es exactamente el punto original.
        out[0] = p;
        out
    }

    /// Ángulos (radianes) de las líneas guía a dibujar (rayos desde el centro si no hay reflexión).
    pub fn guide_angles(&self) -> (Vec<f32>, bool) {
        let n = self.lines.clamp(2, 16);
        let tau = std::f32::consts::TAU;
        if self.mirror && n % 2 == 0 {
            // Ejes completos (rectas) de las reflexiones.
            ((0..n / 2).map(|k| self.angle + k as f32 * tau / n as f32).collect(), true)
        } else {
            ((0..n).map(|k| self.angle + k as f32 * tau / n as f32).collect(), false)
        }
    }
}

/// Bloqueo de un trazo a una guía.
#[derive(Clone, Copy, Debug)]
pub enum Lock {
    Line { o: Pos2, d: Vec2 },
    Circle { c: Pos2, r: f32 },
}

impl Lock {
    pub fn project(&self, p: Pos2) -> Pos2 {
        match *self {
            Lock::Line { o, d } => o + d * (p - o).dot(d),
            Lock::Circle { c, r } => {
                let v = p - c;
                if v.length() < 1e-4 {
                    pos2(c.x + r, c.y)
                } else {
                    c + v.normalized() * r
                }
            }
        }
    }
}

/// Estado de ajuste de un trazo en curso.
#[derive(Clone, Debug, Default)]
pub enum Snap {
    #[default]
    None,
    Fixed(Lock),
    /// Perspectiva: aún por decidir hacia qué guía se bloquea (al primer movimiento significativo).
    Choose { origin: Pos2, dirs: Vec<Vec2> },
}

impl Snap {
    /// Ajusta la posición actual `cur` del trazo que empezó en `start`.
    pub fn apply(&mut self, start: Pos2, cur: Pos2) -> Pos2 {
        if let Snap::Choose { origin, dirs } = self {
            let v = cur - *origin;
            if v.length() < LOCK_MIN_DIST {
                return cur;
            }
            let vn = v.normalized();
            let best = dirs
                .iter()
                .copied()
                .max_by(|a, b| a.dot(vn).abs().partial_cmp(&b.dot(vn).abs()).unwrap_or(std::cmp::Ordering::Equal));
            match best {
                Some(d) => *self = Snap::Fixed(Lock::Line { o: *origin, d }),
                None => {
                    *self = Snap::None;
                    return cur;
                }
            }
        }
        let _ = start;
        match self {
            Snap::Fixed(l) => l.project(cur),
            _ => cur,
        }
    }
}

/// Conjunto de reglas del documento.
#[derive(Clone, Debug)]
pub struct RulerSet {
    pub rulers: Vec<Ruler>,
    pub selected: Option<usize>,
    /// "Ajustar a regla".
    pub snap: bool,
    /// "Mostrar reglas".
    pub visible: bool,
}

impl Default for RulerSet {
    fn default() -> Self {
        Self { rulers: Vec::new(), selected: None, snap: true, visible: true }
    }
}

impl RulerSet {
    pub fn add(&mut self, r: Ruler) {
        self.rulers.push(r);
        self.selected = Some(self.rulers.len() - 1);
    }

    pub fn remove_selected(&mut self) -> bool {
        match self.selected.take() {
            Some(i) if i < self.rulers.len() => {
                self.rulers.remove(i);
                true
            }
            _ => false,
        }
    }

    pub fn clear(&mut self) {
        self.rulers.clear();
        self.selected = None;
    }

    /// Primera simetría activa (la seleccionada tiene prioridad).
    pub fn active_symmetry(&self) -> Option<SymCfg> {
        self.priority_order().into_iter().find_map(|i| self.rulers[i].sym_cfg())
    }

    /// Índices por prioridad: la seleccionada primero, luego de la más nueva a la más antigua.
    fn priority_order(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.rulers.len()).rev().collect();
        if let Some(s) = self.selected {
            if let Some(pos) = v.iter().position(|&i| i == s) {
                v.remove(pos);
                v.insert(0, s);
            }
        }
        v
    }

    /// Prepara el ajuste de un trazo que empieza en `start`. Devuelve el estado y el inicio ajustado.
    pub fn begin_snap(&self, start: Pos2) -> (Snap, Pos2) {
        if !self.snap {
            return (Snap::None, start);
        }
        for i in self.priority_order() {
            let r = &self.rulers[i];
            if !r.enabled || !r.kind.snaps() {
                continue;
            }
            match r.kind {
                RulerKind::Linear if r.pts.len() == 2 => {
                    let d = r.dir();
                    let lock = Lock::Line { o: r.pts[0], d };
                    let p = lock.project(start);
                    if p.distance(start) <= LINEAR_CAPTURE {
                        return (Snap::Fixed(lock), p);
                    }
                }
                RulerKind::Parallel if r.pts.len() == 2 => {
                    return (Snap::Fixed(Lock::Line { o: start, d: r.dir() }), start);
                }
                RulerKind::Radial if !r.pts.is_empty() => {
                    let d = normalize(start - r.pts[0], vec2(1.0, 0.0));
                    return (Snap::Fixed(Lock::Line { o: r.pts[0], d }), start);
                }
                RulerKind::Circle if !r.pts.is_empty() => {
                    let rad = start.distance(r.pts[0]);
                    if rad > 1.0 {
                        return (Snap::Fixed(Lock::Circle { c: r.pts[0], r: rad }), start);
                    }
                }
                RulerKind::Perspective if !r.pts.is_empty() => {
                    let mut dirs: Vec<Vec2> = r
                        .pts
                        .iter()
                        .filter(|vp| vp.distance(start) > 1.0)
                        .map(|vp| normalize(*vp - start, vec2(1.0, 0.0)))
                        .collect();
                    match r.pts.len() {
                        1 => {
                            dirs.push(vec2(1.0, 0.0));
                            dirs.push(vec2(0.0, 1.0));
                        }
                        2 => dirs.push(vec2(0.0, 1.0)),
                        _ => {}
                    }
                    return (Snap::Choose { origin: start, dirs }, start);
                }
                _ => {}
            }
        }
        (Snap::None, start)
    }
}

fn normalize(v: Vec2, fallback: Vec2) -> Vec2 {
    let l = v.length();
    if l < 1e-6 {
        fallback
    } else {
        v / l
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_snap_projects_onto_line() {
        let mut set = RulerSet::default();
        set.add(Ruler::new(RulerKind::Linear, vec![pos2(0.0, 0.0), pos2(100.0, 100.0)]));
        let (mut snap, start) = set.begin_snap(pos2(20.0, 22.0));
        assert!((start.x - start.y).abs() < 1e-3);
        let p = snap.apply(start, pos2(60.0, 40.0));
        assert!((p.x - 50.0).abs() < 1e-3 && (p.y - 50.0).abs() < 1e-3);
    }

    #[test]
    fn linear_ignored_when_far() {
        let mut set = RulerSet::default();
        set.add(Ruler::new(RulerKind::Linear, vec![pos2(0.0, 0.0), pos2(100.0, 0.0)]));
        let (snap, _) = set.begin_snap(pos2(50.0, 300.0));
        assert!(matches!(snap, Snap::None));
    }

    #[test]
    fn symmetry_two_lines_mirrors() {
        let mut r = Ruler::new(RulerKind::Symmetry, vec![pos2(100.0, 100.0), pos2(100.0, 0.0)]);
        r.lines = 2;
        r.mirror = true;
        let pts = r.symmetric_points(pos2(130.0, 80.0));
        assert_eq!(pts.len(), 2);
        // Eje vertical en x = 100: el espejo de (130, 80) es (70, 80).
        assert!((pts[1].x - 70.0).abs() < 1e-3 && (pts[1].y - 80.0).abs() < 1e-3);
    }

    #[test]
    fn symmetry_six_lines_rotational_count() {
        let mut r = Ruler::new(RulerKind::Symmetry, vec![pos2(0.0, 0.0), pos2(1.0, 0.0)]);
        r.lines = 6;
        r.mirror = false;
        let pts = r.symmetric_points(pos2(10.0, 0.0));
        assert_eq!(pts.len(), 6);
        for p in &pts {
            assert!((p.to_vec2().length() - 10.0).abs() < 1e-3);
        }
    }

    #[test]
    fn symmetry_mirror_group_sizes() {
        let mut r = Ruler::new(RulerKind::Symmetry, vec![pos2(0.0, 0.0), pos2(1.0, 0.0)]);
        r.lines = 6;
        r.mirror = true;
        assert_eq!(r.symmetric_points(pos2(10.0, 3.0)).len(), 6);
    }

    #[test]
    fn perspective_snap_goes_toward_vanishing_point() {
        let mut set = RulerSet::default();
        set.add(Ruler::new(RulerKind::Perspective, vec![pos2(1000.0, 0.0), pos2(-1000.0, 0.0)]));
        let start = pos2(0.0, 100.0);
        let (mut snap, s) = set.begin_snap(start);
        // Movimiento casi hacia el VP derecho (1000, 0): debe bloquearse en esa línea.
        let p = snap.apply(s, pos2(200.0, 80.0));
        let to_vp = (pos2(1000.0, 0.0) - start).normalized();
        let got = (p - start).normalized();
        assert!(to_vp.dot(got).abs() > 0.9999);
    }

    #[test]
    fn concentric_circle_keeps_radius() {
        let mut set = RulerSet::default();
        set.add(Ruler::new(RulerKind::Circle, vec![pos2(0.0, 0.0)]));
        let (mut snap, s) = set.begin_snap(pos2(50.0, 0.0));
        let p = snap.apply(s, pos2(100.0, 100.0));
        assert!((p.to_vec2().length() - 50.0).abs() < 1e-3);
    }

    #[test]
    fn snap_disabled_is_identity() {
        let mut set = RulerSet::default();
        set.add(Ruler::new(RulerKind::Parallel, vec![pos2(0.0, 0.0), pos2(1.0, 0.0)]));
        set.snap = false;
        let (mut snap, s) = set.begin_snap(pos2(5.0, 5.0));
        assert_eq!(snap.apply(s, pos2(9.0, 40.0)), pos2(9.0, 40.0));
    }
}
