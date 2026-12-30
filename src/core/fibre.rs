//! Injection de la lumière d'une étoile dans une fibre optique (bonnette d'injection d'un
//! spectrographe alimenté par fibre) : objet à l'infini, face d'entrée de la fibre au sommet du
//! plan image, axe de la fibre selon l'axe local du plan image.
//!
//! Pour chaque rayon de la pupille qui atteint la fibre, on regarde s'il entre dans le cône
//! d'acceptance (sin θ ≤ ON) et quelle part de l'image d'une étoile étalée par la turbulence
//! (profil de Moffat, β = 4,765) centrée sur son point d'impact tombe dans le cœur. La moyenne
//! sur les rayons et les longueurs d'onde (pondérées) donne la part de la lumière du télescope
//! qui entre dans la fibre, sans les pertes de Fresnel ni la diffraction (tache d'Airy donnée à
//! part).

use crate::core::raytracer::{VisePupille, coordonnees_image, tracer_rayon_unique};
use crate::core::spectre::{sans_bords, sans_obstruction};
use crate::core::types::{Fibre, OpticalSystem};
use serde::{Deserialize, Serialize};

/// Exposant du profil de Moffat de la turbulence (Trujillo et al. 2001)
pub const BETA_MOFFAT: f64 = 4.765;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CouplageSeeing {
    /// Largeur à mi-hauteur de l'image de l'étoile (secondes d'arc)
    pub seeing_fwhm_arcsec: f64,
    /// Part de la lumière arrivée sur la face de la fibre qui tombe dans le cœur
    pub part_dans_coeur: f64,
    /// Part qui entre vraiment dans la fibre : dans le cœur et dans le cône d'acceptance, rapportée
    /// à la lumière qui sort du télescope (bords des optiques compris)
    pub part_injectee: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InjectionFibre {
    pub champ: (f64, f64),
    pub fibre: Fibre,
    /// Échelle sur la face de la fibre (µm par seconde d'arc)
    pub echelle_um_par_arcsec: f64,
    /// Diamètre du cœur vu sur le ciel (secondes d'arc)
    pub coeur_arcsec: f64,
    /// Ouverture numérique du faisceau (rayon le plus incliné sur l'axe de la fibre)
    pub ouverture_numerique_faisceau: f64,
    /// Nombre d'ouverture équivalent du faisceau, 1 / (2 ON)
    pub nombre_ouverture_faisceau: f64,
    /// Inclinaison du rayon principal sur l'axe de la fibre (degrés) : 0 = faisceau télécentrique
    pub inclinaison_rayon_principal_deg: f64,
    /// Part des rayons dans le cône d'acceptance de la fibre
    pub part_dans_ouverture: f64,
    /// Lumière transmise par les bords des optiques (rapportée au système sans bords, l'obstruction
    /// centrale comptée des deux côtés)
    pub transmission_bords: f64,
    /// Centre de la tache (centroïde polychromatique) par rapport au centre du cœur (µm)
    pub decentrement_um: (f64, f64),
    /// Tache géométrique polychromatique : écart quadratique autour du centroïde et rayon maximal (µm)
    pub tache_rms_um: f64,
    pub tache_rayon_max_um: f64,
    /// Diamètre de la tache d'Airy à la longueur d'onde de référence, 2,44 λ N (µm)
    pub airy_um: f64,
    /// Décalage de guidage appliqué à l'étoile (secondes d'arc, selon X)
    pub decalage_guidage_arcsec: f64,
    pub couplage: Vec<CouplageSeeing>,
}

/// Points d'une grille hexapolaire de `n` anneaux (densité uniforme sur la pupille)
fn grille(n: usize) -> Vec<(f64, f64)> {
    let mut pts = vec![(0.0, 0.0)];
    for k in 1..=n {
        let r = k as f64 / n as f64;
        for j in 0..6 * k {
            let t = std::f64::consts::TAU * j as f64 / (6 * k) as f64;
            pts.push((r * t.cos(), r * t.sin()));
        }
    }
    pts
}

/// Part d'un profil de Moffat (largeur à mi-hauteur `fwhm`) dont le centre est à `s` du centre
/// d'un disque de rayon `r`, tombant dans ce disque (mêmes unités). Intégration numérique en
/// coordonnées polaires autour du centre du disque.
pub fn part_moffat_dans_disque(fwhm: f64, r: f64, s: f64) -> f64 {
    if fwhm <= 0.0 {
        return if s <= r { 1.0 } else { 0.0 };
    }
    let alpha = fwhm / (2.0 * (2f64.powf(1.0 / BETA_MOFFAT) - 1.0).sqrt());
    let total = std::f64::consts::PI * alpha * alpha / (BETA_MOFFAT - 1.0);
    let (n_r, n_t) = (48usize, 96usize);
    let mut somme = 0.0;
    for i in 0..n_r {
        let rho = r * (i as f64 + 0.5) / n_r as f64;
        let d_aire = rho * (r / n_r as f64) * (std::f64::consts::TAU / n_t as f64);
        for j in 0..n_t {
            let t = std::f64::consts::TAU * (j as f64 + 0.5) / n_t as f64;
            let (x, y) = (rho * t.cos() - s, rho * t.sin());
            somme += (1.0 + (x * x + y * y) / (alpha * alpha)).powf(-BETA_MOFFAT) * d_aire;
        }
    }
    (somme / total).min(1.0)
}

/// Table de `part_moffat_dans_disque` en fonction de l'écart au centre, interpolée linéairement
struct TablePart {
    pas: f64,
    valeurs: Vec<f64>,
}

impl TablePart {
    fn nouvelle(fwhm: f64, r: f64) -> Self {
        let s_max = r + 8.0 * fwhm.max(r * 1e-3);
        let n = 400usize;
        let pas = s_max / n as f64;
        Self { pas, valeurs: (0..=n).map(|k| part_moffat_dans_disque(fwhm, r, k as f64 * pas)).collect() }
    }

    fn part(&self, s: f64) -> f64 {
        let x = s / self.pas;
        let k = x.floor() as usize;
        if k + 1 >= self.valeurs.len() {
            return 0.0;
        }
        let f = x - k as f64;
        self.valeurs[k] * (1.0 - f) + self.valeurs[k + 1] * f
    }
}

/// Analyse de l'injection dans la fibre pour le champ `champ` (degrés), avec les largeurs de
/// turbulence `seeings_arcsec` et un décalage de guidage de l'étoile selon X (secondes d'arc).
pub fn analyser_injection(
    sys: &OpticalSystem,
    champ: (f64, f64),
    fibre: Fibre,
    seeings_arcsec: &[f64],
    decalage_arcsec: f64,
) -> Result<InjectionFibre, String> {
    if sys.objet_fini().is_some() {
        return Err(tr!(
            "l'injection dans une fibre se calcule avec un objet à l'infini (étoile)",
            "fiber injection is computed with an object at infinity (star)",
            "die Fasereinkopplung wird mit einem Objekt im Unendlichen (Stern) berechnet"
        )
        .to_string());
    }
    if !(fibre.coeur_um > 0.0 && fibre.ouverture_numerique > 0.0 && fibre.ouverture_numerique < 1.0) {
        return Err(tr!("fibre invalide (cœur > 0, 0 < ON < 1)", "invalid fiber (core > 0, 0 < NA < 1)", "ungültige Faser (Kern > 0, 0 < NA < 1)").to_string());
    }
    let reperes = sys.reperes();
    let axe = reperes.last().map(|r| r.axe()).ok_or_else(|| "système vide".to_string())?;
    let vise = VisePupille::calculer(sys);
    let sys_ref = sans_obstruction(sys);
    let l_ref = sys.longueur_onde_ref_nm;

    // Échelle : déplacement du rayon principal pour un petit changement de champ
    let position = |c: (f64, f64)| -> Option<(f64, f64)> {
        let tr = tracer_rayon_unique(&sys_ref, vise.rayon(0.0, 0.0, c.0, c.1, l_ref), c, (0.0, 0.0));
        tr.impact_plan_image().map(|h| coordonnees_image(&sys_ref, h))
    };
    let delta = 1.0 / 3600.0;
    let (ax, bx) = (position((champ.0 - delta, champ.1)), position((champ.0 + delta, champ.1)));
    let (ay, by) = (position((champ.0, champ.1 - delta)), position((champ.0, champ.1 + delta)));
    let (Some(ax), Some(bx), Some(ay), Some(by)) = (ax, bx, ay, by) else {
        return Err(tr!(
            "le rayon principal n'atteint pas la face de la fibre",
            "the chief ray does not reach the fiber face",
            "der Hauptstrahl erreicht die Faserstirnfläche nicht"
        )
        .to_string());
    };
    // Jacobien en mm par seconde d'arc
    let jx = ((bx.0 - ax.0) / 2.0, (bx.1 - ax.1) / 2.0);
    let jy = ((by.0 - ay.0) / 2.0, (by.1 - ay.1) / 2.0);
    let echelle_mm = (jx.0 * jy.1 - jx.1 * jy.0).abs().sqrt();
    if !(echelle_mm > 0.0) {
        return Err(tr!("échelle nulle sur la face de la fibre", "zero plate scale on the fiber face", "Abbildungsmaßstab null auf der Faserstirnfläche").to_string());
    }
    let inclinaison_principal = {
        let tr = tracer_rayon_unique(&sys_ref, vise.rayon(0.0, 0.0, champ.0, champ.1, l_ref), champ, (0.0, 0.0));
        tr.impact_plan_image()
            .map(|h| h.direction_sortante.normalize().dot(&axe).abs().clamp(-1.0, 1.0).acos().to_degrees())
            .unwrap_or(f64::NAN)
    };

    // Rayons de la pupille, toutes longueurs d'onde
    let points = grille(10);
    let libre = sans_bords(sys);
    let vise_libre = VisePupille::calculer(&libre);
    let ondes: Vec<(f64, f64)> = if sys.longueurs_onde.is_empty() {
        vec![(l_ref, 1.0)]
    } else {
        sys.longueurs_onde.iter().map(|w| (w.valeur_nm, w.poids.max(0.0))).collect()
    };
    let decal = (decalage_arcsec * jx.0, decalage_arcsec * jx.1);
    // (x, y en mm, dans le cône, poids)
    let mut impacts: Vec<(f64, f64, bool, f64)> = Vec::new();
    let (mut poids_libre, mut na_max) = (0.0, 0.0_f64);
    for &(l, w) in &ondes {
        for &(px, py) in &points {
            let passe = tracer_rayon_unique(&libre, vise_libre.rayon(px, py, champ.0, champ.1, l), champ, (px, py))
                .impact_plan_image()
                .is_some();
            if passe {
                poids_libre += w;
            }
            let tr = tracer_rayon_unique(sys, vise.rayon(px, py, champ.0, champ.1, l), champ, (px, py));
            if let Some(h) = tr.impact_plan_image() {
                let (x, y) = coordonnees_image(sys, h);
                let sin_t = h.direction_sortante.normalize().cross(&axe).norm();
                na_max = na_max.max(sin_t);
                impacts.push((x + decal.0, y + decal.1, sin_t <= fibre.ouverture_numerique, w));
            }
        }
    }
    let poids_total: f64 = impacts.iter().map(|p| p.3).sum();
    if impacts.len() < 3 || poids_total <= 0.0 {
        return Err(tr!(
            "trop peu de rayons atteignent la face de la fibre",
            "too few rays reach the fiber face",
            "zu wenige Strahlen erreichen die Faserstirnfläche"
        )
        .to_string());
    }
    let cx = impacts.iter().map(|p| p.0 * p.3).sum::<f64>() / poids_total;
    let cy = impacts.iter().map(|p| p.1 * p.3).sum::<f64>() / poids_total;
    let rms = (impacts.iter().map(|p| p.3 * ((p.0 - cx).powi(2) + (p.1 - cy).powi(2))).sum::<f64>() / poids_total).sqrt();
    let r_max = impacts.iter().map(|p| (p.0 - cx).hypot(p.1 - cy)).fold(0.0, f64::max);
    let part_ouverture = impacts.iter().filter(|p| p.2).map(|p| p.3).sum::<f64>() / poids_total;
    let transmission = if poids_libre > 0.0 { (poids_total / poids_libre).min(1.0) } else { 1.0 };

    let rayon_coeur_mm = fibre.coeur_um * 1e-3 / 2.0;
    let couplage = seeings_arcsec
        .iter()
        .map(|&seeing| {
            let table = TablePart::nouvelle(seeing.max(0.0) * echelle_mm, rayon_coeur_mm);
            let (mut dans, mut injecte) = (0.0, 0.0);
            for p in &impacts {
                let f = table.part(p.0.hypot(p.1)) * p.3;
                dans += f;
                if p.2 {
                    injecte += f;
                }
            }
            CouplageSeeing {
                seeing_fwhm_arcsec: seeing,
                part_dans_coeur: dans / poids_total,
                part_injectee: injecte / poids_total * transmission,
            }
        })
        .collect();

    let na = na_max.min(0.999);
    let nombre = 1.0 / (2.0 * na.max(1e-9));
    Ok(InjectionFibre {
        champ,
        fibre,
        echelle_um_par_arcsec: echelle_mm * 1e3,
        coeur_arcsec: fibre.coeur_um * 1e-3 / echelle_mm,
        ouverture_numerique_faisceau: na,
        nombre_ouverture_faisceau: nombre,
        inclinaison_rayon_principal_deg: inclinaison_principal,
        part_dans_ouverture: part_ouverture,
        transmission_bords: transmission,
        decentrement_um: ((cx - decal.0) * 1e3, (cy - decal.1) * 1e3),
        tache_rms_um: rms * 1e3,
        tache_rayon_max_um: r_max * 1e3,
        airy_um: 2.44 * l_ref * 1e-3 * nombre,
        decalage_guidage_arcsec: decalage_arcsec,
        couplage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::types::{ApertureSpec, Surface, SurfaceType, Wavelength};

    /// Télescope parfait (lentille idéale) de 200 mm à f/`n`, fibre au foyer
    fn telescope(n: f64) -> OpticalSystem {
        let f = 200.0 * n;
        let mut lentille = Surface::nouvelle(SurfaceType::Ideale, f64::INFINITY, f, "AIR", 110.0);
        lentille.focale_ideale_mm = f;
        lentille.est_diaphragme = true;
        let mut s = OpticalSystem::nouveau("télescope parfait", 550.0);
        s.longueurs_onde = vec![Wavelength::new(550.0, 1.0, "550")];
        s.ouverture = ApertureSpec::PupilleEntreeMm(200.0);
        s.champs_deg = vec![(0.0, 0.0)];
        s.surfaces = vec![lentille, Surface::plan_image(5.0)];
        s
    }

    #[test]
    fn moffat_entier_et_centre() {
        // Disque très grand : toute la lumière ; centre sur un bord lointain : rien
        assert!((part_moffat_dans_disque(1.0, 50.0, 0.0) - 1.0).abs() < 2e-3);
        assert!(part_moffat_dans_disque(1.0, 1.0, 30.0) < 1e-4);
        // Moffat β = 4,765 : la moitié de la lumière tombe dans le rayon r½ = α √(2^(1/(β−1)) − 1)
        let fwhm = 2.0;
        let alpha = fwhm / (2.0 * (2f64.powf(1.0 / BETA_MOFFAT) - 1.0).sqrt());
        let r_demi = alpha * (2f64.powf(1.0 / (BETA_MOFFAT - 1.0)) - 1.0).sqrt();
        assert!((part_moffat_dans_disque(fwhm, r_demi, 0.0) - 0.5).abs() < 2e-3);
    }

    #[test]
    fn telescope_parfait_f5() {
        let s = telescope(5.0);
        let inj = analyser_injection(&s, (0.0, 0.0), Fibre { coeur_um: 50.0, ouverture_numerique: 0.22 }, &[0.0, 2.0, 100.0], 0.0)
            .unwrap();
        // F = 1000 mm : 4,848 µm par seconde d'arc, cœur de 50 µm = 10,3″
        assert!((inj.echelle_um_par_arcsec - 4.8481).abs() < 2e-3, "{}", inj.echelle_um_par_arcsec);
        assert!((inj.coeur_arcsec - 10.313).abs() < 0.01);
        // f/5 : ON = sin(atan(1/10)) ≈ 0,0995, tout dans les 0,22 de la fibre
        assert!((inj.ouverture_numerique_faisceau - 0.0995).abs() < 1e-3);
        assert_eq!(inj.part_dans_ouverture, 1.0);
        assert!(inj.tache_rms_um < 1e-6);
        assert!((inj.couplage[0].part_injectee - 1.0).abs() < 1e-9);
        // 2″ dans 10,3″ : presque tout ; turbulence énorme : presque rien
        assert!(inj.couplage[1].part_injectee > 0.97 && inj.couplage[1].part_injectee < 1.0);
        assert!(inj.couplage[2].part_injectee < 0.01);
    }

    #[test]
    fn faisceau_trop_ouvert_et_guidage() {
        // f/2 : ON ≈ 0,24 > 0,22 : le bord du faisceau sort du cône d'acceptance
        let s = telescope(2.0);
        let inj = analyser_injection(&s, (0.0, 0.0), Fibre::default(), &[0.0], 0.0).unwrap();
        assert!(inj.part_dans_ouverture < 1.0 && inj.part_dans_ouverture > 0.6);
        // Étoile décalée d'un diamètre de cœur : hors de la fibre
        let s = telescope(5.0);
        let inj = analyser_injection(&s, (0.0, 0.0), Fibre::default(), &[1.0], 11.0).unwrap();
        assert!(inj.couplage[0].part_injectee < 0.02, "{}", inj.couplage[0].part_injectee);
    }
}
