//! Partie des surfaces à dessiner : une pièce taillée hors axe (parabole hors axe…) n'est que le
//! morceau qui reçoit le faisceau, pas la surface mère entière autour de son sommet.

use crate::core::{
    raytracer::tracer_grille_hexapolaire,
    types::{OpticalSystem, Point3, Repere, Surface},
};

/// Disque dessiné sur une surface, dans son repère local
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Zone {
    pub cx: f64,
    pub cy: f64,
    pub rayon: f64,
    /// Morceau hors axe : le sommet de la surface n'est pas sur la pièce
    pub hors_axe: bool,
}

impl Zone {
    /// Point global de la surface, à (dx, dy) du centre de la zone
    pub fn point(&self, surf: &Surface, rep: &Repere, dx: f64, dy: f64) -> Option<Point3> {
        let (x, y) = (self.cx + dx, self.cy + dy);
        surf.fleche(x.hypot(y)).map(|f| rep.vers_global(x, y, f))
    }
}

/// Zone à dessiner de chaque surface : tout le diamètre, sauf si les faisceaux de tous les champs
/// passent loin du sommet sur une petite partie de la surface
pub fn zones(sys: &OpticalSystem) -> Vec<Zone> {
    // Bornes [x min, x max, y min, y max] des impacts, dans le repère local
    let mut bornes: Vec<Option<[f64; 4]>> = vec![None; sys.surfaces.len()];
    let reperes = sys.reperes();
    // Seuls les systèmes à axe replié ou à pièces décentrées ont des morceaux hors axe
    if sys.est_hors_axe() || sys.a_des_coupures() {
        for &(hx, hy) in &sys.champs_deg {
            for t in tracer_grille_hexapolaire(sys, hx, hy, 3, sys.longueur_onde_ref_nm) {
                for h in &t.impacts {
                    let Some(rep) = reperes.get(h.index_surface) else { continue };
                    let p = rep.rotation.inverse() * (h.point_global - rep.origine);
                    let b = bornes[h.index_surface].get_or_insert([p.x, p.x, p.y, p.y]);
                    *b = [b[0].min(p.x), b[1].max(p.x), b[2].min(p.y), b[3].max(p.y)];
                }
            }
        }
    }
    sys.surfaces
        .iter()
        .zip(bornes)
        .map(|(s, b)| {
            let sd = s.semi_diametre;
            let entiere = Zone { cx: 0.0, cy: 0.0, rayon: sd, hors_axe: false };
            let Some([x0, x1, y0, y1]) = b else { return entiere };
            let (cx, cy) = (0.5 * (x0 + x1), 0.5 * (y0 + y1));
            // Marge de 25 % autour du faisceau, comme sur une vraie pièce
            let rayon = (0.5 * (x1 - x0).max(y1 - y0) * 1.25).max(0.02 * sd);
            if !s.est_coupure() && rayon < 0.5 * sd && cx.hypot(cy) > rayon + 0.1 * sd {
                Zone { cx, cy, rayon, hors_axe: true }
            } else {
                entiere
            }
        })
        .collect()
}

/// Boîte [z min, z max, y min, y max] et plus grand demi-diamètre de ce qui est dessiné
pub fn cadrage(sys: &OpticalSystem, zones: &[Zone]) -> ([f64; 4], f64) {
    let max_sd = zones.iter().map(|z| z.rayon).fold(15.0_f64, f64::max);
    if !zones.iter().any(|z| z.hors_axe) {
        return (sys.boite_englobante(), max_sd);
    }
    let mut b = [0.0_f64; 4];
    for ((surf, rep), zone) in sys.surfaces.iter().zip(sys.reperes()).zip(zones) {
        if surf.est_coupure() {
            continue;
        }
        for dy in [-zone.rayon, 0.0, zone.rayon] {
            if let Some(p) = zone.point(surf, &rep, 0.0, dy) {
                b = [b[0].min(p.z), b[1].max(p.z), b[2].min(p.y), b[3].max(p.y)];
            }
        }
    }
    (b, max_sd)
}

/// Axe à dessiner : l'axe replié du système, ou la ligne qui joint les pièces quand l'une d'elles
/// est hors axe (l'axe passerait sinon par un sommet qui n'existe pas)
pub fn axe(sys: &OpticalSystem, zones: &[Zone]) -> Vec<Point3> {
    if !zones.iter().any(|z| z.hors_axe) {
        return sys.points_axe();
    }
    sys.surfaces
        .iter()
        .zip(sys.reperes())
        .zip(zones)
        .filter(|((s, _), _)| !s.est_coupure())
        .filter_map(|((s, r), z)| z.point(s, &r, 0.0, 0.0))
        .collect()
}

/// Surface suivante, ruptures de repère passées : face arrière d'une pièce en verre
pub fn surface_suivante(sys: &OpticalSystem, idx: usize) -> Option<usize> {
    (idx + 1..sys.surfaces.len()).find(|&j| !sys.surfaces[j].est_coupure())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        presets::creer_telescope_cassegrain,
        types::{ApertureSpec, SurfaceType},
    };

    #[test]
    fn systeme_centre_dessine_en_entier() {
        let sys = creer_telescope_cassegrain();
        let z = zones(&sys);
        assert!(z.iter().zip(&sys.surfaces).all(|(z, s)| !z.hors_axe && z.rayon == s.semi_diametre));
        assert_eq!(cadrage(&sys, &z).0, sys.boite_englobante());
    }

    #[test]
    fn parabole_hors_axe_reduite_au_morceau_utile() {
        // Miroir parabolique f = 100 décentré de 60 mm, faisceau Ø10 autour de l'axe
        let mut sys = creer_telescope_cassegrain();
        sys.surfaces.truncate(1);
        sys.ouverture = ApertureSpec::PupilleEntreeMm(10.0);
        sys.champs_deg = vec![(0.0, 0.0)];
        let s = &mut sys.surfaces[0];
        s.type_surface = SurfaceType::Conique;
        s.rayon = -200.0;
        s.conique = -1.0;
        s.semi_diametre = 80.0;
        s.decentrement = [0.0, -60.0];
        s.rayon_obstruction = 0.0;
        let z = zones(&sys)[0];
        assert!(z.hors_axe, "{z:?}");
        assert!((z.cy - 60.0).abs() < 0.5 && z.cx.abs() < 1e-6, "{z:?}");
        assert!((z.rayon - 6.25).abs() < 0.5, "{z:?}");
    }
}
