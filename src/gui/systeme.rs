//! Paramètres du système (objet, ouverture, champs, longueurs d'onde, afocal) et vue spectro.

use super::aberrations::{Courbe, echelle, graphe};
use super::*;
use crate::core::glass::{LAMBDA_C_NM, LAMBDA_F_NM};
use crate::core::spectre::couleur_spectrale;
use crate::core::types::{ApertureSpec, Wavelength};

impl FreeOpticalGuiApp {
    pub(super) fn dessiner_fenetre_systeme(&mut self, ctx: &Context) {
        if !self.fenetre_systeme {
            return;
        }
        let mut ouverte = true;
        let mut modifie = false;
        let sys = &mut self.systeme;
        let ondes = &mut self.ondes;
        egui::Window::new(
            RichText::new(tr!(" Paramètres du système ", " System settings ", " Systemeinstellungen ")).monospace().strong(),
        )
        .open(&mut ouverte)
        .collapsible(false)
        .resizable(true)
        .default_width(480.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
                ui.label(RichText::new(tr!("OBJET", "OBJECT", "OBJEKT")).monospace().strong().color(COL_DOS_YELLOW));
                let mut fini = sys.objet_fini().is_some();
                ui.horizontal(|ui| {
                    modifie |= ui.radio_value(&mut fini, false, tr!("À l'infini (champs en degrés)", "At infinity (fields in degrees)", "Im Unendlichen (Felder in Grad)")).changed();
                    modifie |= ui.radio_value(&mut fini, true, tr!("À distance finie (champs en mm)", "At finite distance (fields in mm)", "In endlicher Entfernung (Felder in mm)")).changed();
                });
                if fini {
                    let mut d = sys.distance_objet_mm.filter(|d| *d > 0.0).unwrap_or(100.0);
                    ui.horizontal(|ui| {
                        ui.label(tr!("Distance de l'objet à la 1re surface (mm)", "Distance from object to 1st surface (mm)", "Abstand vom Objekt zur 1. Fläche (mm)"));
                        modifie |= ui.add(egui::DragValue::new(&mut d).speed(1.0).range(0.001..=1e9)).changed();
                    });
                    sys.distance_objet_mm = Some(d);
                } else {
                    sys.distance_objet_mm = None;
                }
                modifie |= ui
                    .checkbox(
                        &mut sys.afocal,
                        tr!(
                            "Espace image afocal (oculaire, jumelles, élargisseur de faisceau) : analyses en angles",
                            "Afocal image space (eyepiece, binoculars, beam expander): angular analyses",
                            "Afokaler Bildraum (Okular, Fernglas, Strahlaufweiter): Analysen in Winkeln"
                        ),
                    )
                    .changed();
                ui.separator();

                ui.label(RichText::new(tr!("OUVERTURE", "APERTURE", "ÖFFNUNG")).monospace().strong().color(COL_DOS_YELLOW));
                let (mut genre, mut valeur) = match sys.ouverture {
                    ApertureSpec::PupilleEntreeMm(v) => (0, v),
                    ApertureSpec::NombreOuverture(v) => (1, v),
                    ApertureSpec::OuvertureNumeriqueObjet(v) => (2, v),
                };
                ui.horizontal(|ui| {
                    modifie |= ui.radio_value(&mut genre, 0, tr!("Pupille d'entrée Ø (mm)", "Entrance pupil Ø (mm)", "Eintrittspupille Ø (mm)")).changed();
                    modifie |= ui.radio_value(&mut genre, 1, "F/#").changed();
                    modifie |= ui.radio_value(&mut genre, 2, tr!("Ouverture numérique objet", "Object-space NA", "Objektseitige NA")).changed();
                });
                modifie |= ui.add(egui::DragValue::new(&mut valeur).speed(0.01).range(1e-4..=1e6)).changed();
                sys.ouverture = match genre {
                    1 => ApertureSpec::NombreOuverture(valeur),
                    2 => ApertureSpec::OuvertureNumeriqueObjet(valeur.min(0.99)),
                    _ => ApertureSpec::PupilleEntreeMm(valeur),
                };
                modifie |= ui
                    .checkbox(
                        &mut sys.visee_reelle,
                        tr!(
                            "Visée réelle des rayons sur le diaphragme (systèmes repliés, prismes, ruptures de repère)",
                            "Real ray aiming at the stop (folded systems, prisms, coordinate breaks)",
                            "Reale Strahlzielung auf die Blende (gefaltete Systeme, Prismen, Koordinatenbrüche)"
                        ),
                    )
                    .changed();
                ui.separator();

                let unite = sys.unite_champ();
                ui.label(
                    RichText::new(trf!("CHAMPS ({})", "FIELDS ({})", "FELDER ({})", unite)).monospace().strong().color(COL_DOS_YELLOW),
                );
                let mut retirer = None;
                egui::Grid::new("grille_champs").spacing([8.0, 3.0]).show(ui, |ui| {
                    for (i, c) in sys.champs_deg.iter_mut().enumerate() {
                        ui.label(format!("#{}", i + 1));
                        ui.label("X");
                        modifie |= ui.add(egui::DragValue::new(&mut c.0).speed(0.01)).changed();
                        ui.label("Y");
                        modifie |= ui.add(egui::DragValue::new(&mut c.1).speed(0.01)).changed();
                        if ui.small_button("−").clicked() {
                            retirer = Some(i);
                        }
                        ui.end_row();
                    }
                });
                if let Some(i) = retirer {
                    sys.champs_deg.remove(i);
                    modifie = true;
                }
                if ui.button(tr!("+ Ajouter un champ", "+ Add a field", "+ Feld hinzufügen")).clicked() {
                    let dernier = sys.champs_deg.last().copied().unwrap_or((0.0, 0.0));
                    sys.champs_deg.push((dernier.0, dernier.1 + 1.0));
                    modifie = true;
                }
                ui.separator();

                ui.label(RichText::new(tr!("LONGUEURS D'ONDE (nm, poids)", "WAVELENGTHS (nm, weight)", "WELLENLÄNGEN (nm, Gewicht)")).monospace().strong().color(COL_DOS_YELLOW));
                let mut retirer = None;
                let mut reference = sys.longueur_onde_ref_nm;
                egui::Grid::new("grille_lambdas").spacing([8.0, 3.0]).show(ui, |ui| {
                    for (i, w) in sys.longueurs_onde.iter_mut().enumerate() {
                        modifie |= ui.add(egui::DragValue::new(&mut w.valeur_nm).speed(0.5).range(100.0..=20000.0).suffix(" nm")).changed();
                        modifie |= ui.add(egui::DragValue::new(&mut w.poids).speed(0.05).range(0.0..=100.0)).changed();
                        if ui.radio((w.valeur_nm - reference).abs() < 1e-9, tr!("réf.", "ref.", "Ref.")).clicked() {
                            reference = w.valeur_nm;
                            modifie = true;
                        }
                        if ui.small_button("−").clicked() {
                            retirer = Some(i);
                        }
                        ui.end_row();
                    }
                });
                if let Some(i) = retirer {
                    if sys.longueurs_onde.len() > 1 {
                        sys.longueurs_onde.remove(i);
                        modifie = true;
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr!("+ Ajouter", "+ Add", "+ Hinzufügen")).clicked() {
                        let l = sys.longueurs_onde.last().map(|w| w.valeur_nm + 50.0).unwrap_or(LAMBDA_D_NM);
                        sys.longueurs_onde.push(Wavelength::new(l, 1.0, format!("{l:.1} nm")));
                        modifie = true;
                    }
                    if ui.button(tr!("Visible F, d, C", "Visible F, d, C", "Sichtbar F, d, C")).clicked() {
                        sys.longueurs_onde = Wavelength::visible_fdc();
                        reference = LAMBDA_D_NM;
                        modifie = true;
                    }
                    if ui.button(tr!("Raie d seule", "d line only", "Nur d-Linie")).clicked() {
                        sys.longueurs_onde = vec![Wavelength::new(LAMBDA_D_NM, 1.0, "d")];
                        reference = LAMBDA_D_NM;
                        modifie = true;
                    }
                    if ui.button(tr!("Spectro 400–700 nm", "Spectro 400–700 nm", "Spektro 400–700 nm")).clicked() {
                        sys.longueurs_onde = [400.0, LAMBDA_F_NM, LAMBDA_D_NM, LAMBDA_C_NM, 700.0]
                            .iter()
                            .map(|&l| Wavelength::new(l, 1.0, format!("{l:.1} nm")))
                            .collect();
                        reference = LAMBDA_D_NM;
                        modifie = true;
                    }
                });
                if !sys.longueurs_onde.iter().any(|w| (w.valeur_nm - reference).abs() < 1e-9) {
                    reference = sys.longueurs_onde.first().map(|w| w.valeur_nm).unwrap_or(LAMBDA_D_NM);
                }
                sys.longueur_onde_ref_nm = reference;
                ui.separator();

                ui.label(RichText::new(tr!("FIBRE OPTIQUE", "OPTICAL FIBER", "LICHTLEITFASER")).monospace().strong().color(COL_DOS_YELLOW));
                let mut avec_fibre = sys.fibre.is_some();
                let entree = sys.objet_fini().is_some();
                modifie |= ui
                    .checkbox(
                        &mut avec_fibre,
                        if entree {
                            tr!(
                                "Fibre à l'entrée du spectrographe (le cœur remplace la fente, image ronde)",
                                "Fiber at the spectrograph entrance (the core replaces the slit, round image)",
                                "Faser am Spektrographeneingang (der Kern ersetzt den Spalt, rundes Bild)"
                            )
                        } else {
                            tr!(
                                "Fibre au plan image (bonnette d'injection)",
                                "Fiber at the image plane (injection unit)",
                                "Faser in der Bildebene (Einkoppeleinheit)"
                            )
                        },
                    )
                    .changed();
                if avec_fibre {
                    let mut f = sys.fibre.unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.label(tr!("Cœur Ø", "Core Ø", "Kern Ø"));
                        modifie |= ui.add(egui::DragValue::new(&mut f.coeur_um).speed(0.5).range(1.0..=2000.0).suffix(" µm")).changed();
                        ui.label(tr!("Ouverture numérique", "Numerical aperture", "Numerische Apertur"));
                        modifie |= ui.add(egui::DragValue::new(&mut f.ouverture_numerique).speed(0.005).range(0.01..=0.95)).changed();
                    });
                    sys.fibre = Some(f);
                    if !entree {
                        if modifie {
                            ondes.invalider();
                        }
                        match ondes.injection(sys) {
                            Some(Ok(r)) => {
                                ui.label(RichText::new(trf!(
                                    "Cœur = {:.2}″ sur le ciel ({:.3} µm/″), faisceau f/{:.2} (ON {:.3}), {:.0} % des rayons dans l'ON de la fibre",
                                    "Core = {:.2}″ on the sky ({:.3} µm/″), beam f/{:.2} (NA {:.3}), {:.0} % of rays within the fiber NA",
                                    "Kern = {:.2}″ am Himmel ({:.3} µm/″), Bündel f/{:.2} (NA {:.3}), {:.0} % der Strahlen in der Faser-NA",
                                    r.coeur_arcsec,
                                    r.echelle_um_par_arcsec,
                                    r.nombre_ouverture_faisceau,
                                    r.ouverture_numerique_faisceau,
                                    100.0 * r.part_dans_ouverture
                                )).monospace());
                                ui.label(RichText::new(trf!(
                                    "Tache RMS {:.1} µm (Airy {:.1} µm), décentrement {:.1} / {:.1} µm, rayon principal incliné de {:.2}°",
                                    "RMS spot {:.1} µm (Airy {:.1} µm), decentering {:.1} / {:.1} µm, chief ray tilted by {:.2}°",
                                    "RMS-Fleck {:.1} µm (Airy {:.1} µm), Dezentrierung {:.1} / {:.1} µm, Hauptstrahl um {:.2}° geneigt",
                                    r.tache_rms_um,
                                    r.airy_um,
                                    r.decentrement_um.0,
                                    r.decentrement_um.1,
                                    r.inclinaison_rayon_principal_deg
                                )).monospace());
                                let parts: Vec<String> = r
                                    .couplage
                                    .iter()
                                    .map(|c| format!("{:.0}″ : {:.0} %", c.seeing_fwhm_arcsec, 100.0 * c.part_injectee))
                                    .collect();
                                ui.label(RichText::new(trf!(
                                    "Lumière injectée selon la turbulence : {}",
                                    "Light injected versus seeing: {}",
                                    "Eingekoppeltes Licht je nach Seeing: {}",
                                    parts.join("   ")
                                )).monospace().strong());
                            }
                            Some(Err(e)) => {
                                ui.label(RichText::new(e.as_str()).color(egui::Color32::LIGHT_RED));
                            }
                            None => {}
                        }
                    }
                } else {
                    sys.fibre = None;
                }
            });
        });
        if modifie {
            self.recalculer();
        }
        if !ouverte {
            self.fenetre_systeme = false;
        }
    }

    pub(super) fn dessiner_spectre(&mut self, ui: &mut egui::Ui) {
        let fini = self.systeme.objet_fini().is_some();
        let (mut lmin, mut lmax) = self.ondes.domaine_spectral(&self.systeme);
        let mut fente = self.ondes.fente(&self.systeme);
        let blaze = AnalysesOndes::a_reseau_blaze(&self.systeme);
        let mut echelle_vue = blaze && self.ondes.vue_echellogramme.unwrap_or(true);
        let (mut det_l, mut det_h) = self.systeme.detecteur_mm.unwrap_or((0.0, 0.0));
        let mut change = false;
        let mut change_det = false;
        self.selecteurs_ondes(ui, true);
        ui.horizontal_wrapped(|ui| {
            if blaze {
                let avant = echelle_vue;
                ui.selectable_value(&mut echelle_vue, true, tr!("Échellogramme", "Echellogram", "Echellogramm"));
                ui.selectable_value(&mut echelle_vue, false, tr!("Un ordre", "One order", "Eine Ordnung"));
                if avant != echelle_vue {
                    self.ondes.vue_echellogramme = Some(echelle_vue);
                }
                ui.separator();
            }
            ui.label(RichText::new(tr!("Domaine :", "Range:", "Bereich:")).monospace());
            change |= ui.add(egui::DragValue::new(&mut lmin).speed(1.0).range(100.0..=20000.0).suffix(" nm")).changed();
            ui.label(tr!("à", "to", "bis"));
            change |= ui.add(egui::DragValue::new(&mut lmax).speed(1.0).range(100.0..=20000.0).suffix(" nm")).changed();
            if let Some(f) = crate::core::spectre::fibre_entree(&self.systeme) {
                ui.label(
                    RichText::new(trf!(
                        "Entrée : fibre Ø{:.1} µm, ON {:.2} (Paramètres du système)",
                        "Entrance: fiber Ø{:.1} µm, NA {:.2} (System settings)",
                        "Eingang: Faser Ø{:.1} µm, NA {:.2} (Systemeinstellungen)",
                        f.coeur_um,
                        f.ouverture_numerique
                    ))
                    .monospace(),
                );
            } else {
                ui.label(RichText::new(tr!("Largeur de fente :", "Slit width:", "Spaltbreite:")).monospace());
                let suffixe = if fini { " µm" } else { " \"" };
                change |= ui.add(egui::DragValue::new(&mut fente).speed(0.1).range(0.01..=1e5).suffix(suffixe)).changed();
            }
            if blaze {
                ui.label(RichText::new(tr!("Détecteur :", "Detector:", "Detektor:")).monospace());
                change_det |= ui.add(egui::DragValue::new(&mut det_l).speed(0.1).range(0.0..=1000.0).suffix(" mm")).changed();
                ui.label("×");
                change_det |= ui.add(egui::DragValue::new(&mut det_h).speed(0.1).range(0.0..=1000.0).suffix(" mm")).changed();
            }
        });
        if change {
            self.ondes.spectre_min_nm = lmin;
            self.ondes.spectre_max_nm = lmax.max(lmin + 1.0);
            self.ondes.largeur_fente = fente;
            self.ondes.invalider();
        }
        if change_det {
            self.systeme.detecteur_mm = (det_l > 0.0 && det_h > 0.0).then_some((det_l, det_h));
            self.recalculer();
        }
        if echelle_vue {
            self.dessiner_echellogramme(ui);
            return;
        }
        let s = match self.ondes.spectre(&self.systeme) {
            Ok(s) => s.clone(),
            Err(e) => {
                let e = e.clone();
                Self::afficher_erreur_onde(ui, &e);
                return;
            }
        };
        let k = s.longueurs_onde_nm.len() / 2;
        ui.label(
            RichText::new(trf!(
                "Spectre {:.2} mm  |  à {:.1} nm : dispersion {:.3} nm/mm, image de fente {:.2} µm, tache RMS {:.2} µm, R = λ/Δλ ≈ {:.0}",
                "Spectrum {:.2} mm  |  at {:.1} nm: dispersion {:.3} nm/mm, slit image {:.2} µm, RMS spot {:.2} µm, R = λ/Δλ ≈ {:.0}",
                "Spektrum {:.2} mm  |  bei {:.1} nm: Dispersion {:.3} nm/mm, Spaltbild {:.2} µm, RMS-Spot {:.2} µm, R = λ/Δλ ≈ {:.0}",
                s.longueur_spectre_mm,
                s.longueurs_onde_nm[k],
                s.dispersion_nm_mm[k].unwrap_or(f64::NAN),
                s.image_fente_um.unwrap_or(f64::NAN),
                s.tache_rms_um[k].unwrap_or(f64::NAN),
                s.resolution[k].unwrap_or(f64::NAN)
            ))
            .monospace()
            .strong()
            .color(COL_DOS_YELLOW),
        );

        let dispo = ui.available_size();
        let taille_carte = Vec2::new(dispo.x * 0.5 - 6.0, dispo.y);
        let taille_courbe = Vec2::new(dispo.x * 0.5 - 6.0, dispo.y * 0.5 - 4.0);
        ui.horizontal(|ui| {
            // Carte du détecteur : position de chaque longueur d'onde, couleur spectrale
            let (rect, _) = ui.allocate_exact_size(taille_carte, Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, COL_DOS_CANVAS);
            let pts: Vec<(f64, f64, f64)> = s
                .positions_mm
                .iter()
                .zip(&s.longueurs_onde_nm)
                .filter_map(|(p, &l)| p.map(|p| (p.0, p.1, l)))
                .collect();
            let (cx, cy) = pts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
            let n = pts.len().max(1) as f64;
            let (cx, cy) = (cx / n, cy / n);
            let demi = pts.iter().map(|p| (p.0 - cx).abs().max((p.1 - cy).abs())).fold(0.5_f64, f64::max) * 1.15;
            let echelle_px = (rect.width().min(rect.height()) as f64 - 40.0) / (2.0 * demi);
            let vers = |x: f64, y: f64| {
                rect.center() + Vec2::new(((x - cx) * echelle_px) as f32, -((y - cy) * echelle_px) as f32)
            };
            let police = FontId::new(11.0, FontFamily::Monospace);
            for (i, &(x, y, l)) in pts.iter().enumerate() {
                let (r, g, b) = couleur_spectrale(l);
                let c = Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8);
                painter.circle_filled(vers(x, y), 4.0, c);
                if i == 0 || i + 1 == pts.len() || i == pts.len() / 2 {
                    painter.text(vers(x, y) + Vec2::new(8.0, -8.0), Align2::LEFT_BOTTOM, format!("{l:.0} nm"), police.clone(), COL_DOS_WHITE);
                }
            }
            painter.text(
                rect.left_bottom() + Vec2::new(6.0, -6.0),
                Align2::LEFT_BOTTOM,
                trf!(
                    "détecteur : ±{:.2} mm autour de ({:.2}, {:.2})",
                    "detector: ±{:.2} mm around ({:.2}, {:.2})",
                    "Detektor: ±{:.2} mm um ({:.2}, {:.2})",
                    demi,
                    cx,
                    cy
                ),
                police,
                COL_DOS_GRAY,
            );
            ui.vertical(|ui| {
                let courbe = |v: &Vec<Option<f64>>, c: Color32| Courbe {
                    points: s.longueurs_onde_nm.iter().zip(v).filter_map(|(&l, y)| y.map(|y| (l, y))).collect(),
                    couleur: c,
                    tirets: false,
                };
                let (a, b) = (s.longueurs_onde_nm[0], *s.longueurs_onde_nm.last().unwrap_or(&1.0));
                let ed = echelle(s.dispersion_nm_mm.iter().flatten().copied(), 0.01);
                graphe(ui, taille_courbe, tr!("Dispersion (nm/mm)", "Dispersion (nm/mm)", "Dispersion (nm/mm)"), "λ (nm)", (a, b), (0.0, ed), &[courbe(&s.dispersion_nm_mm, COL_DOS_CYAN)]);
                let er = echelle(s.resolution.iter().flatten().copied(), 1.0);
                graphe(ui, taille_courbe, tr!("Pouvoir de résolution R = λ/Δλ", "Resolving power R = λ/Δλ", "Auflösungsvermögen R = λ/Δλ"), "λ (nm)", (a, b), (0.0, er), &[courbe(&s.resolution, COL_DOS_GREEN)]);
            });
        });
    }

    /// Échellogramme : chaque ordre tracé sur le détecteur dans sa couleur, d'autant plus clair
    /// que l'efficacité de blaze est forte ; raies de repère ; survol = λ, R, tache, efficacité
    fn dessiner_echellogramme(&mut self, ui: &mut egui::Ui) {
        let e = match self.ondes.echellogramme(&self.systeme) {
            Ok(e) => e.clone(),
            Err(e) => {
                let e = e.clone();
                Self::afficher_erreur_onde(ui, &e);
                return;
            }
        };
        let detecteur = self.systeme.detecteur_mm.filter(|d| d.0 > 0.0 && d.1 > 0.0);
        let mut r_tous: Vec<f64> = e.ordres.iter().flat_map(|o| o.spectre.resolution.iter().flatten().copied()).collect();
        r_tous.sort_by(f64::total_cmp);
        let mediane = r_tous.get(r_tous.len() / 2).copied().unwrap_or(f64::NAN);
        let (m_a, m_b) = e.ordres.iter().fold((i32::MAX, i32::MIN), |(a, b), o| (a.min(o.ordre.abs()), b.max(o.ordre.abs())));
        let couverture = e.couverture_nm.map(|(a, b)| format!("{a:.1} – {b:.1} nm")).unwrap_or_else(|| "—".into());
        let lacunes: f64 = e.lacunes_nm.iter().map(|(a, b)| b - a).filter(|d| *d > 0.05).sum();
        ui.label(
            RichText::new(trf!(
                "Ordres {} à {}  |  couverture {}{}  |  R médian {:.0} ({:.0} à {:.0})  |  écart mini entre ordres {:.3} mm",
                "Orders {} to {}  |  coverage {}{}  |  median R {:.0} ({:.0} to {:.0})  |  smallest order spacing {:.3} mm",
                "Ordnungen {} bis {}  |  Abdeckung {}{}  |  R-Median {:.0} ({:.0} bis {:.0})  |  kleinster Ordnungsabstand {:.3} mm",
                m_a,
                m_b,
                couverture,
                if lacunes > 0.0 { trf!(" (lacunes {:.1} nm)", " (gaps {:.1} nm)", " (Lücken {:.1} nm)", lacunes) } else { String::new() },
                mediane,
                r_tous.first().copied().unwrap_or(f64::NAN),
                r_tous.last().copied().unwrap_or(f64::NAN),
                e.ecart_min_mm.unwrap_or(f64::NAN)
            ))
            .monospace()
            .strong()
            .color(COL_DOS_YELLOW),
        );
        if e.points_coupes > 0 {
            let surfaces: Vec<String> = e.surfaces_coupure.iter().map(|i| (i + 1).to_string()).collect();
            ui.label(
                RichText::new(trf!(
                    "Attention : faisceau coupé par le bord des surfaces {} : {} points, lumière transmise jusqu'à {:.0} % seulement ; leur tache et leur R ne portent que sur la partie transmise (flattés)",
                    "Warning: beam clipped by the edge of surfaces {}: {} points, down to {:.0} % of the light transmitted; their spot and R only use the transmitted part (optimistic)",
                    "Achtung: Bündel vom Rand der Flächen {} beschnitten: {} Punkte, nur noch {:.0} % des Lichts durchgelassen; Fleck und R beruhen nur auf dem durchgelassenen Teil (zu günstig)",
                    surfaces.join(", "),
                    e.points_coupes,
                    100.0 * e.transmission_min.unwrap_or(1.0)
                ))
                .monospace()
                .color(COL_DOS_RED),
            );
        }
        if !e.ordres_perdus.is_empty() {
            ui.label(
                RichText::new(trf!(
                    "Ordres hors du détecteur ou non tracés : {:?}",
                    "Orders off the detector or not traced: {:?}",
                    "Ordnungen außerhalb des Detektors oder nicht verfolgt: {:?}",
                    e.ordres_perdus
                ))
                .monospace()
                .color(COL_DOS_GRAY),
            );
        }
        // Points (x, y, λ, ordre, index dans l'ordre)
        let mut xmin = f64::INFINITY;
        let mut xmax = f64::NEG_INFINITY;
        let mut ymin = f64::INFINITY;
        let mut ymax = f64::NEG_INFINITY;
        for o in &e.ordres {
            for p in o.spectre.positions_mm.iter().flatten() {
                xmin = xmin.min(p.0);
                xmax = xmax.max(p.0);
                ymin = ymin.min(p.1);
                ymax = ymax.max(p.1);
            }
        }
        if let Some((w, h)) = detecteur {
            xmin = xmin.min(-w / 2.0);
            xmax = xmax.max(w / 2.0);
            ymin = ymin.min(-h / 2.0);
            ymax = ymax.max(h / 2.0);
        }
        if !xmin.is_finite() {
            return;
        }
        let (cx, cy) = ((xmin + xmax) / 2.0, (ymin + ymax) / 2.0);
        let (dx, dy) = ((xmax - xmin).max(0.1) * 1.12, (ymax - ymin).max(0.1) * 1.12);
        let taille = ui.available_size();
        let (rect, reponse) = ui.allocate_exact_size(taille, Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(8, 8, 14));
        let marge = 60.0;
        let ech = ((rect.width() as f64 - 2.0 * marge) / dx).min((rect.height() as f64 - 30.0) / dy).max(1e-6);
        let vers = |x: f64, y: f64| rect.center() + Vec2::new(((x - cx) * ech) as f32, -((y - cy) * ech) as f32);
        let police = FontId::new(11.0, FontFamily::Monospace);
        let petite = FontId::new(10.0, FontFamily::Monospace);
        if let Some((w, h)) = detecteur {
            let r = egui::Rect::from_two_pos(vers(-w / 2.0, -h / 2.0), vers(w / 2.0, h / 2.0));
            painter.rect_filled(r, 0.0, Color32::from_rgb(22, 22, 30));
            painter.rect_stroke(r, 0.0, egui::Stroke::new(1.0, COL_DOS_GRAY), egui::StrokeKind::Middle);
            painter.text(
                r.left_bottom() + Vec2::new(0.0, 4.0),
                Align2::LEFT_TOP,
                trf!("détecteur {:.1} × {:.1} mm", "detector {:.1} × {:.1} mm", "Detektor {:.1} × {:.1} mm", w, h),
                petite.clone(),
                COL_DOS_GRAY,
            );
        }
        let couleur = |l: f64, eta: f64| {
            let (r, g, b) = couleur_spectrale(l);
            let k = 0.3 + 0.7 * eta.clamp(0.0, 1.0);
            Color32::from_rgb((r * 255.0 * k) as u8, (g * 255.0 * k) as u8, (b * 255.0 * k) as u8)
        };
        // Raies de repère (air)
        const RAIES: [(f64, &str); 9] = [
            (656.28, "Hα"),
            (486.13, "Hβ"),
            (434.05, "Hγ"),
            (410.17, "Hδ"),
            (397.01, "Hε"),
            (589.00, "Na D"),
            (393.37, "Ca K"),
            (396.85, "Ca H"),
            (516.73, "Mg b"),
        ];
        let mut survol: Option<(f32, String)> = None;
        let souris = reponse.hover_pos();
        let mut etiq_g: Option<f32> = None;
        let mut etiq_d: Option<f32> = None;
        for o in &e.ordres {
            let sp = &o.spectre;
            let pts: Vec<(f64, f64, f64, usize)> = sp
                .positions_mm
                .iter()
                .zip(&sp.longueurs_onde_nm)
                .enumerate()
                .filter_map(|(i, (p, &l))| p.map(|p| (p.0, p.1, l, i)))
                .collect();
            for w in pts.windows(2) {
                let eta = sp.efficacite_blaze.get(w[0].3).copied().flatten().unwrap_or(1.0);
                painter.line_segment([vers(w[0].0, w[0].1), vers(w[1].0, w[1].1)], egui::Stroke::new(2.5, couleur((w[0].2 + w[1].2) / 2.0, eta)));
            }
            // Étiquettes espacées d'au moins 11 px (ordres serrés dans le bleu)
            if let Some(p) = pts.first() {
                let q = vers(p.0, p.1);
                if etiq_g.is_none_or(|y: f32| (q.y - y).abs() >= 11.0) {
                    painter.text(q - Vec2::new(6.0, 0.0), Align2::RIGHT_CENTER, format!("{}", o.ordre.abs()), petite.clone(), COL_DOS_GRAY);
                    etiq_g = Some(q.y);
                }
            }
            if let Some(p) = pts.last() {
                let q = vers(p.0, p.1);
                if etiq_d.is_none_or(|y: f32| (q.y - y).abs() >= 11.0) {
                    painter.text(q + Vec2::new(6.0, 0.0), Align2::LEFT_CENTER, format!("{:.0}", p.2), petite.clone(), Color32::from_gray(110));
                    etiq_d = Some(q.y);
                }
            }
            for &(lr, nom) in &RAIES {
                for w in pts.windows(2) {
                    let (a, b) = (w[0].2.min(w[1].2), w[0].2.max(w[1].2));
                    if lr >= a && lr <= b && b > a {
                        let t = (lr - w[0].2) / (w[1].2 - w[0].2);
                        let (x, y) = (w[0].0 + t * (w[1].0 - w[0].0), w[0].1 + t * (w[1].1 - w[0].1));
                        let dedans = detecteur.is_none_or(|(dw, dh)| x.abs() <= dw / 2.0 && y.abs() <= dh / 2.0);
                        if dedans {
                            let c = vers(x, y);
                            painter.line_segment([c - Vec2::new(0.0, 6.0), c + Vec2::new(0.0, 6.0)], egui::Stroke::new(1.5, COL_DOS_WHITE));
                            painter.text(c - Vec2::new(0.0, 7.0), Align2::CENTER_BOTTOM, nom, petite.clone(), COL_DOS_WHITE);
                        }
                    }
                }
            }
            if let Some(m) = souris {
                for &(x, y, l, i) in &pts {
                    let d = (vers(x, y) - m).length();
                    if d < 12.0 && survol.as_ref().is_none_or(|s| d < s.0) {
                        let f = |v: &Vec<Option<f64>>, fmt: &dyn Fn(f64) -> String| v.get(i).copied().flatten().map(fmt).unwrap_or_else(|| "—".into());
                        survol = Some((
                            d,
                            trf!(
                                "ordre {}  λ = {:.2} nm\nx = {:.2} mm, y = {:.2} mm\nR = {}  tache RMS {} µm\ndispersion {} nm/mm  efficacité de blaze {}",
                                "order {}  λ = {:.2} nm\nx = {:.2} mm, y = {:.2} mm\nR = {}  RMS spot {} µm\ndispersion {} nm/mm  blaze efficiency {}",
                                "Ordnung {}  λ = {:.2} nm\nx = {:.2} mm, y = {:.2} mm\nR = {}  RMS-Spot {} µm\nDispersion {} nm/mm  Blaze-Effizienz {}",
                                o.ordre.abs(),
                                l,
                                x,
                                y,
                                f(&sp.resolution, &|v| format!("{v:.0}")),
                                f(&sp.tache_rms_um, &|v| format!("{v:.1}")),
                                f(&sp.dispersion_nm_mm, &|v| format!("{v:.3}")),
                                f(&sp.efficacite_blaze, &|v| format!("{:.0} %", 100.0 * v))
                            ),
                        ));
                    }
                }
            }
        }
        painter.text(
            rect.left_top() + Vec2::new(6.0, 6.0),
            Align2::LEFT_TOP,
            tr!(
                "x = dispersion de l'échelle, y = dispersion croisée (repère local du plan image) — clarté = efficacité de blaze",
                "x = echelle dispersion, y = cross dispersion (image plane local frame) — brightness = blaze efficiency",
                "x = Echelle-Dispersion, y = Querdispersion (lokales Bildebenen-System) — Helligkeit = Blaze-Effizienz"
            ),
            police,
            COL_DOS_GRAY,
        );
        if let Some((_, texte)) = survol {
            reponse.on_hover_text_at_pointer(RichText::new(texte).monospace());
        }
    }
}
