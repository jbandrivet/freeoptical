//! Vraies formes des pièces pour les dessins : corps des miroirs et des réseaux (épaisseur, trou
//! central), lentilles avec leur bord et leurs méplats, contours ronds, rectangulaires ou
//! elliptiques. Une pièce tournée hors du plan du dessin y est montrée par sa silhouette.

use crate::core::{
    raytracer::{tracer_eventail_meridional, tracer_grille_hexapolaire},
    types::{OpticalSystem, Point3, Repere, Surface, SurfaceType, Vec3},
    zones::{self, Zone},
};
use std::f64::consts::TAU;

/// Pièce optique placée dans le système
#[derive(Debug, Clone)]
pub struct Forme {
    /// Face optique (miroir) ou face d'entrée (lentille)
    pub avant: usize,
    /// Face de sortie d'une lentille ; aucune pour un miroir
    pub arriere: Option<usize>,
    /// Côté du corps d'un miroir le long de l'axe local de sa face : +1 ou −1
    sens: f64,
    /// Épaisseur au centre d'un miroir (mm)
    pub epaisseur: f64,
    /// Rayon du trou central d'un miroir que le faisceau traverse (0 = pas de trou)
    pub trou: f64,
}

/// Morceau de pièce dans la coupe, en (z, y) : la pièce remplit l'espace entre les deux lignes,
/// parcourues dans le même sens et avec le même nombre de points
#[derive(Debug, Clone)]
pub struct Coupe {
    pub avant: Vec<(f64, f64)>,
    pub arriere: Vec<(f64, f64)>,
}

impl Coupe {
    /// Contour fermé (le premier point n'est pas répété)
    pub fn contour(&self) -> Vec<(f64, f64)> {
        self.avant.iter().chain(self.arriere.iter().rev()).copied().collect()
    }
}

/// Points d'une demi-face dans la coupe, et d'un bord en 3D
const PAS_COUPE: usize = 48;
const PAS_BORD: usize = 48;

/// Demi-largeur de la pièce dans la direction (c, s) de son plan
fn bord(s: &Surface, zone: &Zone, (c, si): (f64, f64)) -> f64 {
    if zone.hors_axe || !s.est_rectangulaire() {
        return zone.rayon;
    }
    let [a, b] = s.ouverture_rect;
    if s.ouverture_elliptique {
        1.0 / (c / a).hypot(si / b)
    } else {
        (a / c.abs().max(1e-12)).min(b / si.abs().max(1e-12))
    }
}

/// Directions du bord ; les coins d'un rectangle en font partie
fn directions(s: &Surface, zone: &Zone) -> Vec<(f64, f64)> {
    let mut angles: Vec<f64> = (0..PAS_BORD).map(|k| TAU * k as f64 / PAS_BORD as f64).collect();
    if s.est_rectangulaire() && !s.ouverture_elliptique && !zone.hors_axe {
        let t = s.ouverture_rect[1].atan2(s.ouverture_rect[0]);
        angles.extend([t, 0.5 * TAU - t, 0.5 * TAU + t, TAU - t]);
        angles.sort_by(f64::total_cmp);
        angles.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    }
    angles.into_iter().map(|t| (t.cos(), t.sin())).collect()
}

/// Flèche au point (x, y) local ; au-delà du bord optique, la face est prolongée par un méplat
fn fleche(s: &Surface, x: f64, y: f64, limite: f64) -> f64 {
    s.fleche(x.hypot(y).min(limite)).unwrap_or(0.0)
}

/// Pièces du système, dans l'ordre des surfaces. Les cubes séparateurs, les lentilles idéales et
/// les surfaces isolées n'en font pas partie : elles gardent leur propre dessin.
pub fn formes(sys: &OpticalSystem, zones_sys: &[Zone]) -> Vec<Forme> {
    let reperes = sys.reperes();
    let mut rayons = Vec::new();
    for &(hx, hy) in sys.champs_deg.iter().take(1).chain([(0.0, 0.0)].iter().filter(|_| sys.champs_deg.is_empty())) {
        rayons.extend(tracer_grille_hexapolaire(sys, hx, hy, 3, sys.longueur_onde_ref_nm));
        rayons.extend(tracer_eventail_meridional(sys, hy, 9, sys.longueur_onde_ref_nm));
    }
    let mut v = Vec::new();
    for (i, s) in sys.surfaces.iter().enumerate() {
        if matches!(s.type_surface, SurfaceType::CoupureRepere | SurfaceType::Ideale) || s.semi_diametre <= 0.0 {
            continue;
        }
        let verre = sys.catalogue.resoudre(&s.verre);
        if verre.est_miroir() {
            let (rep, zone) = (&reperes[i], &zones_sys[i]);
            // La lumière vient du côté poli : le corps est de l'autre côté
            let mut somme = 0.0;
            let mut trou = 0.0_f64;
            for t in &rayons {
                let Some(k) = t.impacts.iter().position(|h| h.index_surface == i) else { continue };
                let depuis = if k == 0 { t.rayon_initial.origine } else { t.impacts[k - 1].point_global };
                somme += (rep.rotation.inverse() * (t.impacts[k].point_global - depuis)).z.signum();
                if t.vignette || zone.hors_axe {
                    continue;
                }
                // Faisceau qui repasse à travers le miroir (Cassegrain) : il y a un trou
                // Les points posés sur la pièce même (rupture de repère), dans l'épaisseur de son
                // creux ou de son bombé, ne comptent pas
                let creux = s.fleche(zone.cx.hypot(zone.cy) + zone.rayon).unwrap_or(0.0).abs();
                let sur_piece = 1.05 * creux + 1e-3 * zone.rayon;
                let mut avant: Option<Point3> = None;
                for h in &t.impacts[k + 1..] {
                    let b = rep.vers_local(&h.point_global);
                    if b.z.abs() < sur_piece {
                        continue;
                    }
                    if let Some(a) = avant.filter(|a| a.z * b.z < 0.0) {
                        let p = a + (b - a) * (a.z / (a.z - b.z));
                        let r = p.x.hypot(p.y);
                        if r < 0.6 * zone.rayon {
                            trou = trou.max(r);
                        }
                    }
                    avant = Some(b);
                }
            }
            let sens = if somme != 0.0 { f64::signum(somme) } else { 1.0 };
            let epaisseur = if s.epaisseur_piece_mm > 0.0 { s.epaisseur_piece_mm } else { 0.25 * petit_rayon(s, zone) };
            // Un trou un peu plus large que le faisceau, comme sur une vraie pièce
            let trou = if trou > 0.0 { (1.15 * trou).max(0.05 * zone.rayon) } else { 0.0 };
            v.push(Forme { avant: i, arriere: None, sens, epaisseur, trou });
        } else if matches!(verre.kind, crate::core::glass::MediumKind::Verre { .. }) && !est_cube(s) {
            let suivante = zones::surface_suivante(sys, i).filter(|&j| sys.surfaces[j].type_surface != SurfaceType::Ideale);
            if let Some(j) = suivante {
                v.push(Forme { avant: i, arriere: Some(j), sens: 1.0, epaisseur: 0.0, trou: 0.0 });
            }
        }
    }
    v
}

/// Plus petite demi-largeur de la pièce
fn petit_rayon(s: &Surface, zone: &Zone) -> f64 {
    if s.est_rectangulaire() && !zone.hors_axe { s.ouverture_rect[0].min(s.ouverture_rect[1]) } else { zone.rayon }
}

/// Cube séparateur, reconnu à son commentaire
pub fn est_cube(s: &Surface) -> bool {
    let c = s.commentaire.to_uppercase();
    c.contains("CUBE") || c.contains("SEPARAT") || c.contains("SÉPARAT") || c.contains("HYPOT")
}

impl Forme {
    /// Position locale du dos plat d'un miroir ; le bord garde au moins le tiers de l'épaisseur
    fn dos(&self, s: &Surface, zone: &Zone) -> f64 {
        let r = directions(s, zone).iter().map(|&d| bord(s, zone, d)).fold(0.0, f64::max);
        let creux = directions(s, zone)
            .iter()
            .map(|&(c, si)| self.sens * fleche(s, zone.cx + r * c, zone.cy + r * si, f64::INFINITY))
            .fold(0.0, f64::max);
        let centre = self.sens * fleche(s, zone.cx, zone.cy, f64::INFINITY);
        self.sens * (centre + self.epaisseur).max(creux + self.epaisseur / 3.0)
    }

    /// Point de la face avant (`dos` faux) ou de l'autre face, dans la direction locale `d`, à la
    /// distance `r` du centre de la pièce
    fn point(&self, sys: &OpticalSystem, reperes: &[Repere], zones_sys: &[Zone], z_dos: f64, dos: bool, d: (f64, f64), r: f64) -> Point3 {
        let i = if dos { self.arriere.unwrap_or(self.avant) } else { self.avant };
        let (s, zone, rep) = (&sys.surfaces[i], &zones_sys[i], &reperes[i]);
        let (x, y) = (zone.cx + r * d.0, zone.cy + r * d.1);
        let z = if dos && self.arriere.is_none() {
            z_dos
        } else {
            let limite = if zone.hors_axe || s.est_rectangulaire() { f64::INFINITY } else { zone.rayon };
            fleche(s, x, y, limite)
        };
        rep.vers_global(x, y, z)
    }

    /// Direction locale d'une direction globale `g`, dans le plan de la surface `i`
    fn direction(reperes: &[Repere], i: usize, g: &Vec3) -> (f64, f64) {
        let l = reperes[i].rotation.inverse() * g;
        let n = l.x.hypot(l.y).max(1e-12);
        (l.x / n, l.y / n)
    }

    /// Demi-largeur extérieure de la pièce dans la direction globale `g` : la plus grande des
    /// deux faces d'une lentille, l'autre étant prolongée par un méplat
    fn demi_largeur(&self, sys: &OpticalSystem, reperes: &[Repere], zones_sys: &[Zone], g: &Vec3) -> f64 {
        let l = |i: usize| bord(&sys.surfaces[i], &zones_sys[i], Self::direction(reperes, i, g));
        self.arriere.map_or(0.0, l).max(l(self.avant))
    }

    /// Pièce dans le plan du dessin (z, y) : sa coupe si son axe est dans ce plan, sinon sa silhouette
    pub fn coupes(&self, sys: &OpticalSystem, reperes: &[Repere], zones_sys: &[Zone]) -> Vec<Coupe> {
        let (s, zone) = (&sys.surfaces[self.avant], &zones_sys[self.avant]);
        let z_dos = if self.arriere.is_none() { self.dos(s, zone) } else { 0.0 };
        let axe = reperes[self.avant].axe();
        if axe.x.abs() > 0.1 {
            let [a, b] = self.bords(sys, reperes, zones_sys);
            let pts: Vec<(f64, f64)> = a.iter().chain(&b).map(|p| (p.z, p.y)).collect();
            let h = enveloppe(pts);
            // Polygone convexe découpé en deux chaînes de même longueur
            let n = h.len().div_ceil(2);
            if h.len() < 3 {
                return Vec::new();
            }
            let arriere: Vec<_> = (0..n).map(|k| h[(h.len() - 1 - k).max(n - 1)]).collect();
            return vec![Coupe { avant: h[..n].to_vec(), arriere }];
        }
        // Direction du plan de la pièce contenue dans le plan du dessin, vers les y croissants
        let mut g = Vec3::new(0.0, axe.z, -axe.y).normalize();
        if g.y < 0.0 || (g.y == 0.0 && g.z < 0.0) {
            g = -g;
        }
        let r = self.demi_largeur(sys, reperes, zones_sys, &g);
        let ligne = |dos: bool, de: f64, a: f64| -> Vec<(f64, f64)> {
            let i = if dos { self.arriere.unwrap_or(self.avant) } else { self.avant };
            let d = Self::direction(reperes, i, &g);
            (0..=PAS_COUPE)
                .map(|k| {
                    let p = self.point(sys, reperes, zones_sys, z_dos, dos, d, de + (a - de) * k as f64 / PAS_COUPE as f64);
                    (p.z, p.y)
                })
                .collect()
        };
        let morceaux = if self.trou > 0.0 { vec![(-r, -self.trou), (self.trou, r)] } else { vec![(-r, r)] };
        morceaux.into_iter().map(|(de, a)| Coupe { avant: ligne(false, de, a), arriere: ligne(true, de, a) }).collect()
    }

    /// Bords des deux faces en 3D : lignes fermées de même longueur
    pub fn bords(&self, sys: &OpticalSystem, reperes: &[Repere], zones_sys: &[Zone]) -> [Vec<Point3>; 2] {
        self.anneau(sys, reperes, zones_sys, None)
    }

    /// Bords du trou central d'un miroir sur ses deux faces
    pub fn bords_trou(&self, sys: &OpticalSystem, reperes: &[Repere], zones_sys: &[Zone]) -> Option<[Vec<Point3>; 2]> {
        (self.trou > 0.0).then(|| self.anneau(sys, reperes, zones_sys, Some(self.trou)))
    }

    fn anneau(&self, sys: &OpticalSystem, reperes: &[Repere], zones_sys: &[Zone], rayon: Option<f64>) -> [Vec<Point3>; 2] {
        let (s, zone) = (&sys.surfaces[self.avant], &zones_sys[self.avant]);
        let z_dos = if self.arriere.is_none() { self.dos(s, zone) } else { 0.0 };
        let mut dirs = directions(s, zone);
        dirs.push(dirs[0]);
        [false, true].map(|dos| {
            dirs.iter()
                .map(|d| {
                    let g = reperes[self.avant].rotation * Vec3::new(d.0, d.1, 0.0);
                    let r = rayon.unwrap_or_else(|| self.demi_largeur(sys, reperes, zones_sys, &g));
                    let i = if dos { self.arriere.unwrap_or(self.avant) } else { self.avant };
                    self.point(sys, reperes, zones_sys, z_dos, dos, Self::direction(reperes, i, &g), r)
                })
                .collect()
        })
    }

    /// Deux méridiens croisés de la face avant, d'un bord à l'autre (interrompus par le trou)
    pub fn meridiens(&self, sys: &OpticalSystem, reperes: &[Repere], zones_sys: &[Zone]) -> Vec<Vec<Point3>> {
        let mut v = Vec::new();
        for d in [(1.0, 0.0), (0.0, 1.0)] {
            let g = reperes[self.avant].rotation * Vec3::new(d.0, d.1, 0.0);
            let r = self.demi_largeur(sys, reperes, zones_sys, &g);
            let morceaux = if self.trou > 0.0 { vec![(-r, -self.trou), (self.trou, r)] } else { vec![(-r, r)] };
            for (de, a) in morceaux {
                v.push((0..=24).map(|k| self.point(sys, reperes, zones_sys, 0.0, false, d, de + (a - de) * k as f64 / 24.0)).collect());
            }
        }
        v
    }
}

/// Agrandit la boîte [z min, z max, y min, y max] pour contenir les coupes
pub fn etendre(boite: &mut [f64; 4], coupes: &[Coupe]) {
    for &(z, y) in coupes.iter().flat_map(|c| c.avant.iter().chain(&c.arriere)) {
        *boite = [boite[0].min(z), boite[1].max(z), boite[2].min(y), boite[3].max(y)];
    }
}

/// Enveloppe convexe de points du plan, dans l'ordre du contour
pub fn enveloppe(mut p: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    p.retain(|q| q.0.is_finite() && q.1.is_finite());
    p.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    p.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9);
    if p.len() < 3 {
        return p;
    }
    let chaine = |points: &mut dyn Iterator<Item = (f64, f64)>| {
        let mut h: Vec<(f64, f64)> = Vec::new();
        for q in points {
            while let [.., a, b] = h[..] {
                if (b.0 - a.0) * (q.1 - a.1) - (b.1 - a.1) * (q.0 - a.0) > 1e-12 {
                    break;
                }
                h.pop();
            }
            h.push(q);
        }
        h.pop();
        h
    };
    let mut bas = chaine(&mut p.iter().copied());
    bas.extend(chaine(&mut p.iter().rev().copied()));
    bas
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::presets::creer_telescope_cassegrain;

    fn toutes(sys: &OpticalSystem) -> (Vec<Forme>, Vec<Vec<Coupe>>) {
        let (z, r) = (zones::zones(sys), sys.reperes());
        let f = formes(sys, &z);
        let c = f.iter().map(|f| f.coupes(sys, &r, &z)).collect();
        (f, c)
    }

    #[test]
    fn cassegrain_corps_derriere_la_face_et_primaire_perce() {
        let mut sys = creer_telescope_cassegrain();
        sys.surfaces[0].epaisseur_piece_mm = 20.0;
        let (f, c) = toutes(&sys);
        assert_eq!(f.len(), 2);
        // La lumière arrive selon +z : corps du primaire vers +z, corps du secondaire vers −z
        let (m1, m2) = (&c[0], &c[1]);
        assert_eq!((m1.len(), m2.len()), (2, 1), "primaire percé, secondaire plein");
        assert!(m1[0].arriere.iter().all(|p| (p.0 - 20.0).abs() < 1e-9), "dos plat à 20 mm du sommet");
        assert!(m2[0].avant.iter().zip(&m2[0].arriere).all(|(a, b)| b.0 < a.0));
        // Aucun rayon ne traverse le verre du primaire
        assert!(f[0].trou > 0.0 && f[0].trou < 0.5 * sys.surfaces[0].semi_diametre);
    }

    #[test]
    fn lentille_avec_meplat_et_bords_paralleles() {
        let mut sys = OpticalSystem::doublet_achromatique_defaut();
        let d = sys.surfaces[1].semi_diametre;
        sys.surfaces[0].semi_diametre = 0.8 * d;
        let (_, c) = toutes(&sys);
        let l = &c[0][0];
        assert!((l.avant.last().unwrap().1 - d).abs() < 1e-9 && (l.arriere.last().unwrap().1 - d).abs() < 1e-9);
        let meplat = sys.surfaces[0].fleche(0.8 * d).unwrap();
        assert!((l.avant.last().unwrap().0 - meplat).abs() < 1e-9);
    }

    #[test]
    fn miroir_rectangulaire_ou_elliptique_tourne_hors_du_plan() {
        let mut sys = creer_telescope_cassegrain();
        sys.surfaces.truncate(1);
        let s = &mut sys.surfaces[0];
        *s = Surface::nouvelle(SurfaceType::Plane, f64::INFINITY, 0.0, "MIROIR", 30.0);
        s.ouverture_rect = [20.0, 10.0];
        s.epaisseur_piece_mm = 5.0;
        let mut b = [0.0; 4];
        etendre(&mut b, &toutes(&sys).1[0]);
        // Vu par la tranche : demi-hauteur 10 selon Y, 5 mm d'épaisseur
        assert!((b[3] - 10.0).abs() < 1e-9 && (b[1] - b[0] - 5.0).abs() < 1e-9, "{b:?}");
        // Tourné de 90° autour de Y : on le voit de face, 40 × 20
        sys.surfaces[0].inclinaison_deg = [0.0, 90.0];
        let mut b = [0.0; 4];
        etendre(&mut b, &toutes(&sys).1[0]);
        assert!((b[1] - b[0] - 40.0).abs() < 1e-6 && (b[3] - b[2] - 20.0).abs() < 1e-6, "{b:?}");
        // Ellipse : les coins ne laissent plus passer la lumière et ne sont plus dessinés
        assert!(!sys.surfaces[0].hors_ouverture(19.0, 9.0));
        sys.surfaces[0].ouverture_elliptique = true;
        assert!(sys.surfaces[0].hors_ouverture(19.0, 9.0) && !sys.surfaces[0].hors_ouverture(19.0, 0.0));
        let c = &toutes(&sys).1[0][0];
        assert!(c.contour().iter().all(|p| (p.0 / 20.0).hypot(p.1 / 10.0) < 1.0 + 1e-6));
    }

    #[test]
    fn miroirs_pleins_malgre_les_ruptures_de_repere() {
        // Réseau et ses ruptures de repère au même point : la lumière ne le traverse pas
        let sys: OpticalSystem = serde_json::from_str(include_str!("essais/tinystarex_edmund.json")).unwrap();
        let (f, c) = toutes(&sys);
        let reseau = f.iter().position(|f| f.arriere.is_none()).unwrap();
        assert_eq!((f[reseau].trou, c[reseau].len()), (0.0, 1));
        // Quatre verres : deux doublets collés
        assert_eq!(f.iter().filter(|f| f.arriere.is_some()).count(), 4);
        // Le primaire reste percé avec une surface fictive posée sur son sommet
        let mut sys = creer_telescope_cassegrain();
        let image = sys.surfaces.pop().unwrap();
        let tirage = sys.surfaces[1].epaisseur;
        let au_primaire = -sys.surfaces[0].epaisseur;
        sys.surfaces[1].epaisseur = au_primaire;
        sys.surfaces.push(Surface::nouvelle(SurfaceType::Plane, f64::INFINITY, tirage - au_primaire, "AIR", 100.0));
        sys.surfaces.push(image);
        // Rupture de repère posée sur le secondaire bombé : il reste plein
        let mut rupture = Surface::nouvelle(SurfaceType::CoupureRepere, f64::INFINITY, sys.surfaces[1].epaisseur, "AIR", 1.0);
        rupture.est_diaphragme = false;
        sys.surfaces[1].epaisseur = 0.0;
        sys.surfaces.insert(2, rupture);
        let c = toutes(&sys).1;
        assert_eq!((c[0].len(), c[1].len()), (2, 1));
    }
}
