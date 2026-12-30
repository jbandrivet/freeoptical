//! Module GUI : Exécutable graphique autonome natif (OpenGL / `eframe` + `egui`)
//! avec esthétique rétro MS-DOS / CAO Zemax, rendu vectoriel haute résolution 2D/3D
//! et contrôle interactif à la souris et au clavier.

mod aberrations;
mod analyses;
mod bath;
mod configurations;
mod optimisation;
mod systeme;
mod fichiers;
mod historique;
mod export;
mod ondes;
mod solves;
mod tolerances;

use crate::{
    i18n::{self, Langue},
    core::{
        onde::AnalysesOndes,
        analysis::{
            LongitudinalAberrationResult, SpotDiagramResult,
            calculer_aberration_spherique_longitudinale, calculer_spot_diagram,
        },
        glass::{LAMBDA_D_NM, MediumKind},
        optimizer::{OptimizationTarget, OptimizationVariable, optimiser_systeme_dls},
        paraxial::{ParaxialData, calculer_paraxial},
        solves::ParametreSolve,
        presets::{creer_interferometre_bath, creer_singlet_aspherique, creer_telescope_cassegrain},
        teloptik::{est_fichier_teloptik, importer_fichier_teloptik},
        zemax::{est_fichier_zemax, importer_fichier_zemax},
        raytracer::{
            TracedRay, snell_descartes_3d, tracer_eventail_meridional, tracer_grille_hexapolaire,
        },
        types::{OpticalSystem, Point3, Repere, Surface, SurfaceType, Vec3},
        formes, zones,
    },
    maj::{self, VersionDisponible},
    ui::app::ActiveView,
};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use eframe::egui::{
    self, Align2, Color32, Context, CornerRadius, FontFamily, FontId, Frame as EguiFrame, Key,
    Margin, Pos2, RichText, Sense, Shape, Stroke, StrokeKind, Vec2,
};

// Palette MS-DOS / CAO Rétro haute lisibilité
const COL_DOS_BG: Color32 = Color32::from_rgb(0, 0, 115);
const COL_DOS_PANEL: Color32 = Color32::from_rgb(0, 18, 145);
const COL_DOS_CANVAS: Color32 = Color32::BLACK;
const COL_DOS_BAR: Color32 = Color32::from_rgb(192, 192, 192);
const COL_DOS_WHITE: Color32 = Color32::from_rgb(245, 245, 245);
const COL_DOS_GRAY: Color32 = Color32::from_rgb(195, 205, 220);
const COL_DOS_YELLOW: Color32 = Color32::from_rgb(255, 255, 85);
const COL_DOS_CYAN: Color32 = Color32::from_rgb(85, 255, 255);
const COL_DOS_GREEN: Color32 = Color32::from_rgb(85, 255, 85);
const COL_DOS_RED: Color32 = Color32::from_rgb(255, 90, 90);
const COL_DOS_ORANGE: Color32 = Color32::from_rgb(255, 175, 45);
const COL_DOS_MAGENTA: Color32 = Color32::from_rgb(255, 105, 255);
const COL_VERRE_FILL: Color32 = Color32::from_rgba_premultiplied(35, 130, 210, 75);
const COL_MIROIR_FILL: Color32 = Color32::from_rgba_premultiplied(95, 90, 110, 200);
const COL_MIROIR_BORD: Color32 = Color32::from_rgb(170, 160, 185);
const COL_CUBE_FILL: Color32 = Color32::from_rgba_premultiplied(80, 150, 230, 65);

/// Calcule les segments 3D des rayons réfléchis à 90° par la lame semi-réfléchissante à 45°
/// de chaque Cube Séparateur traversé par un faisceau de rayons.
/// Retourne une liste de polylignes 3D `[Point_Impact_Diagonale, Point_Sortie_Face_Laterale, Point_Externe]`.
fn calculer_rayons_reflechis_cubes(
    sys: &OpticalSystem,
    positions_z: &[f64],
    rayons: &[TracedRay],
) -> Vec<Vec<Point3>> {
    let mut polylignes = Vec::new();

    for idx in 0..sys.surfaces.len().saturating_sub(1) {
        let surf = &sys.surfaces[idx];
        if !est_cube_separateur(sys, surf) {
            continue;
        }

        // La lame va de (y = -sd, z min) à (y = +sd, z max), même si le cube est traversé vers -Z
        let z1 = positions_z[idx].min(positions_z[idx + 1]);
        let z2 = positions_z[idx].max(positions_z[idx + 1]);
        let dz_cube = z2 - z1;
        if dz_cube < 1e-3 {
            continue;
        }
        let sd = surf.semi_diametre;
        let z_mid = 0.5 * (z1 + z2);

        // Plan diagonal passant par (0, -sd, z1) et (0, +sd, z2) :
        // Equation : (z - z_mid) * sd - y * (dz_cube / 2) = 0
        let n_diag = Vec3::new(0.0, -0.5 * dz_cube, sd).normalize();
        let mat_cube = sys.catalogue.resoudre(&surf.verre);

        for tr in rayons {
            let (Some(h1), Some(h2)) = (tr.impacts.get(idx), tr.impacts.get(idx + 1)) else {
                continue;
            };
            let p1 = h1.point_global;
            let p2 = h2.point_global;
            let seg = p2 - p1;
            let seg_len = seg.norm();
            if seg_len < 1e-6 {
                continue;
            }
            let dir_interne = seg / seg_len;

            // Intersection du rayon interne avec la lame diagonale à 45°
            let centre_cube = Point3::new(0.0, 0.0, z_mid);
            let denom = dir_interne.dot(&n_diag);
            if denom.abs() < 1e-9 {
                continue;
            }
            let t_diag = -(p1 - centre_cube).dot(&n_diag) / denom;
            if t_diag < 0.0 || t_diag > seg_len {
                continue;
            }
            let p_split = p1 + t_diag * dir_interne;

            // Direction réfléchie par la lame séparatrice à 45° (loi de la réflexion vectorielle 3D)
            let Some(dir_refl) = snell_descartes_3d(&dir_interne, &n_diag, 1.0, 1.0, true) else {
                continue;
            };

            // Intersection du rayon réfléchi avec la face latérale du cube (y = +sd ou y = -sd)
            if dir_refl.y.abs() < 1e-6 {
                continue;
            }
            let y_face = if dir_refl.y > 0.0 { sd } else { -sd };
            let t_lat = (y_face - p_split.y) / dir_refl.y;
            if t_lat <= 0.0 {
                continue;
            }
            let p_face_lat = p_split + t_lat * dir_refl;

            // Réfraction en sortie de la face latérale du cube (verre BK7 -> AIR)
            let normale_lat = Vec3::new(0.0, if dir_refl.y > 0.0 { 1.0 } else { -1.0 }, 0.0);
            let n_verre = mat_cube.indice_refraction(tr.longueur_onde_nm);
            let dir_sortie_air =
                snell_descartes_3d(&dir_refl, &normale_lat, n_verre, 1.0, false)
                    .unwrap_or(dir_refl);

            // Prolongement du faisceau réfléchi à l'extérieur du cube jusqu'au plan latéral (y = ±2.65 * sd)
            let y_cible_ext = y_face.signum() * sd * 2.65;
            let t_ext = if dir_sortie_air.y.abs() > 1e-6 {
                ((y_cible_ext - p_face_lat.y) / dir_sortie_air.y).max(0.1)
            } else {
                sd * 1.65
            };
            let p_externe = p_face_lat + t_ext * dir_sortie_air;

            polylignes.push(vec![p_split, p_face_lat, p_externe]);
        }
    }

    polylignes
}

/// Trace un segment en trait continu anticrénelé
fn tracer_segment(painter: &egui::Painter, p1: Pos2, p2: Pos2, epaisseur: f32, couleur: Color32) {
    painter.line_segment([p1, p2], Stroke::new(epaisseur, couleur));
}

/// Trace une polyligne en trait continu anticrénelé
fn tracer_polyligne(painter: &egui::Painter, pts: &[Pos2], epaisseur: f32, couleur: Color32) {
    if pts.len() >= 2 {
        painter.add(Shape::line(pts.to_vec(), Stroke::new(epaisseur, couleur)));
    }
}

/// Face d'entrée d'un cube séparateur 50/50 (repéré par son commentaire)
fn est_cube_separateur(sys: &OpticalSystem, surf: &Surface) -> bool {
    let comm_up = surf.commentaire.to_uppercase();
    (comm_up.contains("CUBE") || comm_up.contains("SEPARAT") || comm_up.contains("SÉPARAT"))
        && est_verre(sys, surf)
}

/// Vrai si le milieu qui suit la surface est un verre réfractif (lentille ou cube)
/// Catalogue de verres Zemax (.agf)
fn est_catalogue_agf(chemin: &Path) -> bool {
    chemin.extension().is_some_and(|e| e.eq_ignore_ascii_case("agf"))
}

fn est_verre(sys: &OpticalSystem, surf: &Surface) -> bool {
    matches!(sys.catalogue.resoudre(&surf.verre).kind, MediumKind::Verre { .. })
}

/// Fichier de sauvegarde du système, dans le répertoire courant

fn titre_fenetre() -> String {
    trf!(
        "FreeOptical v{} — Conception & Simulation Optique Séquentielle",
        "FreeOptical v{} — Sequential Optical Design & Simulation",
        "FreeOptical v{} — Sequentielles Optikdesign & Simulation",
        maj::VERSION_COURANTE
    )
}

/// Lance la fenêtre graphique autonome native de FreeOptical
pub fn executer_gui_autonome(systeme_initial: OpticalSystem) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(titre_fenetre())
            .with_inner_size([1380.0, 860.0])
            .with_min_inner_size([960.0, 640.0])
            // L'app_id relie la fenêtre au lanceur freeoptical.desktop (icône sous Wayland)
            .with_app_id("freeoptical")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!(
                    "../../assets/icons/freeoptical-256.png"
                ))
                .unwrap_or_default(),
            ),
        ..Default::default()
    };

    eframe::run_native(
        "FreeOptical",
        options,
        Box::new(|cc| {
            configurer_theme_dos(&cc.egui_ctx);
            Ok(Box::new(FreeOpticalGuiApp::nouveau(systeme_initial)))
        }),
    )
    .map_err(|e| {
        anyhow::anyhow!(
            "{}",
            trf!(
                "Erreur d'ouverture de la fenêtre graphique : {}",
                "Cannot open the graphical window: {}",
                "Das grafische Fenster kann nicht geöffnet werden: {}",
                e
            )
        )
    })
}

fn configurer_theme_dos(ctx: &Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = COL_DOS_BG;
    visuals.window_fill = COL_DOS_PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(0, 0, 75);
    visuals.faint_bg_color = Color32::from_rgb(0, 30, 155);
    visuals.override_text_color = Some(COL_DOS_WHITE);
    visuals.selection.bg_fill = Color32::from_rgb(0, 150, 180);
    visuals.selection.stroke = Stroke::new(1.5, COL_DOS_YELLOW);
    visuals.widgets.noninteractive.bg_fill = COL_DOS_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, COL_DOS_GRAY);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(0, 40, 165);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, COL_DOS_CYAN);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0, 95, 195);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, COL_DOS_YELLOW);
    visuals.widgets.active.bg_fill = Color32::from_rgb(0, 130, 210);
    visuals.widgets.active.bg_stroke = Stroke::new(2.0, COL_DOS_YELLOW);
    ctx.set_visuals(visuals);
}

/// Étapes de la mise à jour en ligne
#[derive(Clone, Debug)]
pub enum EtatMaj {
    Recherche,
    AJour,
    Disponible(VersionDisponible),
    Installation(String),
    Installee(String),
    Erreur(String),
}

impl EtatMaj {
    /// Texte, couleur du texte et fond du bouton de la barre d'état
    pub fn bouton(&self) -> (String, Color32, Color32) {
        let neutre = (Color32::from_rgb(0, 80, 110), COL_DOS_CYAN);
        let (texte, (fond, couleur)) = match self {
            EtatMaj::AJour => (tr!(" À jour ", " Up to date ", " Aktuell ").to_string(), (Color32::from_rgb(0, 100, 40), COL_DOS_GREEN)),
            // Espaces à droite : place de la pastille rouge
            EtatMaj::Disponible(_) => (
                tr!(" Mise à jour disponible     ", " Update available     ", " Update verfügbar     ").to_string(),
                (Color32::from_rgb(130, 60, 0), COL_DOS_YELLOW),
            ),
            EtatMaj::Recherche => (tr!(" Vérification… ", " Checking… ", " Prüfung… ").to_string(), neutre),
            EtatMaj::Installation(_) => (tr!(" Installation… ", " Installing… ", " Installation… ").to_string(), neutre),
            EtatMaj::Installee(_) => (
                tr!(" Mise à jour installée : redémarrer ", " Update installed: restart ", " Update installiert: neu starten ").to_string(),
                (Color32::from_rgb(130, 60, 0), COL_DOS_YELLOW),
            ),
            EtatMaj::Erreur(_) => (tr!(" Mise à jour ", " Update ", " Update ").to_string(), neutre),
        };
        (texte, couleur, fond)
    }
}

pub struct FreeOpticalGuiApp {
    pub systeme: OpticalSystem,
    pub paraxial: ParaxialData,
    pub spot: SpotDiagramResult,
    pub lsa: LongitudinalAberrationResult,
    pub ligne_selectionnee: usize,
    pub vue_active: ActiveView,
    pub yaw_3d_deg: f64,
    pub pitch_3d_deg: f64,
    pub zoom: f32,
    pub pan_offset: Vec2,
    pub nb_rayons_2d: usize,
    /// Coupe 2D : dessiner aussi les autres configurations, en couleurs
    pub superposer_configs: bool,
    pub statut_message: String,
    pub fenetre_maj: bool,
    pub etat_maj: EtatMaj,
    recepteur_maj: Option<mpsc::Receiver<EtatMaj>>,
    /// Vérification discrète en cours (sans fenêtre) et heure de la prochaine
    verif_maj: Option<mpsc::Receiver<Option<VersionDisponible>>>,
    prochaine_verif_maj: Option<std::time::Instant>,
    pub fenetre_import: bool,
    pub dossier_import: String,
    /// Mode de la fenêtre de fichiers (Ouvrir / Enregistrer sous)
    pub mode_fichiers: fichiers::ModeFichiers,
    /// Nom proposé dans « Enregistrer sous »
    pub nom_enregistrement: String,
    /// Fichier existant dont le remplacement attend une confirmation
    pub confirmer_remplacement: Option<PathBuf>,
    /// Fichier .json du système courant (ouvert ou enregistré), pour « Enregistrer »
    pub chemin_courant: Option<PathBuf>,
    /// Système tel qu'il a été ouvert ou enregistré (JSON), pour savoir s'il a été modifié
    pub systeme_enregistre: String,
    /// Fenêtre « Enregistrer avant de quitter ? » affichée
    pub confirmer_fermeture: bool,
    /// Fermeture acceptée (enregistré, ou quitter sans enregistrer)
    pub fermeture_autorisee: bool,
    /// Quitter dès que l'enregistrement demandé à la fermeture aura réussi
    pub quitter_apres_enregistrement: bool,
    /// Demande de fermeture à envoyer à la prochaine image
    pub fermer_maintenant: bool,
    /// Champ, longueur d'onde et résultats des analyses front d'onde / PSF / FTM
    pub ondes: AnalysesOndes,
    textures_ondes: ondes::TexturesOndes,
    pub psf_log: bool,
    /// Demi-largeur de la PSF affichée, en rayons d'Airy
    pub psf_zoom: f32,
    pub fenetre_optim: bool,
    pub fenetre_systeme: bool,
    /// Spot diagram : chaque longueur d'onde autour de son propre centroïde (spectrographes)
    pub spot_par_lambda: bool,
    pub reglages_optim: optimisation::ReglagesOptimisation,
    /// Fenêtre et analyse de tolérancement
    pub tolerance: tolerances::EtatTolerance,
    /// Résultat du dernier import (réussi, message, avertissements) affiché dans la fenêtre d'import
    pub bilan_import: Option<(bool, String, Vec<String>)>,
    /// Interféromètre de Bath (simulation, réduction, analyse de photos)
    pub bath: bath::EtatBath,
    /// Avertissements des solves (calcul impossible, solve mal placé)
    pub alertes_solves: Vec<String>,
    /// Annuler / Rétablir
    pub historique: historique::Historique,
    /// Historique du système nominal pendant qu'un pire tirage de tolérancement est affiché
    historique_nominal: Option<historique::Historique>,
    /// Exports (images des vues, fiche PDF, plans des lentilles, DXF)
    pub export: export::EtatExport,
    /// Fenêtre des configurations multiples
    pub configs: configurations::EtatConfigurations,
}

impl FreeOpticalGuiApp {
    pub fn nouveau(mut systeme: OpticalSystem) -> Self {
        let alertes_solves = crate::core::solves::appliquer_solves(&mut systeme);
        let paraxial = calculer_paraxial(&systeme);
        let spot = calculer_spot_diagram(&systeme, (0.0, 0.0), 4);
        let lsa = calculer_aberration_spherique_longitudinale(&systeme, 16);
        let statut_message = trf!(
            "PRÊT — Système : {} | EFFL = {:.2} mm | Spot RMS = {:.2} µm", "READY — System: {} | EFFL = {:.2} mm | Spot RMS = {:.2} µm", "BEREIT — System: {} | EFFL = {:.2} mm | Spot RMS = {:.2} µm",
            systeme.nom, paraxial.focale_effl_mm, spot.rayon_rms_um
        );

        let mut app = Self {
            systeme,
            paraxial,
            spot,
            lsa,
            ligne_selectionnee: 0,
            vue_active: ActiveView::Coupe2D,
            yaw_3d_deg: 32.0,
            pitch_3d_deg: 20.0,
            zoom: 1.0,
            pan_offset: Vec2::ZERO,
            nb_rayons_2d: 11,
            superposer_configs: true,
            statut_message,
            fenetre_maj: false,
            etat_maj: EtatMaj::Recherche,
            recepteur_maj: None,
            verif_maj: None,
            prochaine_verif_maj: None,
            fenetre_import: false,
            ondes: AnalysesOndes::default(),
            textures_ondes: ondes::TexturesOndes::default(),
            psf_log: false,
            psf_zoom: 8.0,
            fenetre_optim: false,
            fenetre_systeme: false,
            spot_par_lambda: false,
            reglages_optim: optimisation::ReglagesOptimisation::default(),
            tolerance: tolerances::EtatTolerance::default(),
            dossier_import: fichiers::dossier_initial(),
            mode_fichiers: fichiers::ModeFichiers::Ouvrir,
            nom_enregistrement: String::new(),
            confirmer_remplacement: None,
            chemin_courant: None,
            systeme_enregistre: String::new(),
            confirmer_fermeture: false,
            fermeture_autorisee: false,
            quitter_apres_enregistrement: false,
            fermer_maintenant: false,
            bilan_import: None,
            bath: bath::EtatBath::default(),
            alertes_solves,
            historique: historique::Historique::default(),
            historique_nominal: None,
            export: export::EtatExport::default(),
            configs: configurations::EtatConfigurations::default(),
        };
        app.historique.reinitialiser(&app.systeme);
        app.marquer_enregistre();
        app
    }

    pub fn recalculer(&mut self) {
        self.alertes_solves = crate::core::solves::appliquer_solves(&mut self.systeme);
        self.paraxial = calculer_paraxial(&self.systeme);
        self.spot = calculer_spot_diagram(&self.systeme, (0.0, 0.0), 4);
        self.lsa = calculer_aberration_spherique_longitudinale(&self.systeme, 16);
        self.ondes.invalider();
        if self.ligne_selectionnee >= self.systeme.surfaces.len() {
            self.ligne_selectionnee = self.systeme.surfaces.len().saturating_sub(1);
        }
    }

    pub fn charger_systeme(&mut self, mut sys: OpticalSystem, msg: impl Into<String>) {
        // Les surfaces doivent contenir la configuration active (fichier écrit à la main, MCP)
        let mut msg = msg.into();
        if !sys.configurations.operandes.is_empty() {
            let erreurs = sys.appliquer_configuration(sys.configurations.active);
            if !erreurs.is_empty() {
                msg = format!("{msg} — {}", erreurs.join(" ; "));
            }
        }
        self.systeme = sys;
        self.chemin_courant = None;
        self.ligne_selectionnee = 0;
        self.zoom = 1.0;
        self.pan_offset = Vec2::ZERO;
        self.recalculer();
        self.historique.reinitialiser(&self.systeme);
        self.statut_message = msg;
        self.marquer_enregistre();
    }

    /// Annule la dernière modification du système (Ctrl+Z)
    pub fn annuler(&mut self) {
        match self.historique.annuler(&self.systeme) {
            Some(sys) => {
                self.systeme = sys;
                self.recalculer();
                // Les solves recalculés ne doivent pas compter comme une nouvelle modification
                self.historique.suivre(&self.systeme, false);
                self.statut_message = trf!(
                    "Modification annulée ({} encore annulable(s)) — Ctrl+Y pour la rétablir.",
                    "Change undone ({} more can be undone) — Ctrl+Y to redo it.",
                    "Änderung rückgängig gemacht (noch {} möglich) — Strg+Y zum Wiederherstellen.",
                    self.historique.nb_annulables()
                );
            }
            None => self.statut_message = tr!("Rien à annuler.", "Nothing to undo.", "Nichts rückgängig zu machen.").to_string(),
        }
    }

    /// Rétablit la dernière modification annulée (Ctrl+Y ou Ctrl+Maj+Z)
    pub fn retablir(&mut self) {
        match self.historique.refaire(&self.systeme) {
            Some(sys) => {
                self.systeme = sys;
                self.recalculer();
                self.historique.suivre(&self.systeme, false);
                self.statut_message = tr!("Modification rétablie.", "Change redone.", "Änderung wiederhergestellt.").to_string();
            }
            None => self.statut_message = tr!("Rien à rétablir.", "Nothing to redo.", "Nichts wiederherzustellen.").to_string(),
        }
    }

    /// Mémorise l'état actuel comme « enregistré » (rien à demander à la fermeture)
    pub fn marquer_enregistre(&mut self) {
        self.systeme_enregistre = serde_json::to_string(&self.systeme).unwrap_or_default();
    }

    /// Vrai si le système a changé depuis son ouverture ou son dernier enregistrement
    pub fn est_modifie(&self) -> bool {
        serde_json::to_string(&self.systeme).unwrap_or_default() != self.systeme_enregistre
    }

    /// Fenêtre « Enregistrer les modifications avant de quitter ? »
    fn dessiner_confirmation_fermeture(&mut self, ctx: &Context) {
        if !self.confirmer_fermeture {
            return;
        }
        let mut choix = 0;
        egui::Window::new(RichText::new(tr!(" Quitter FreeOptical ", " Quit FreeOptical ", " FreeOptical beenden ")).monospace().strong())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(trf!(
                    "Le système « {} » a été modifié. Enregistrer les modifications avant de quitter ?",
                    "The system \"{}\" has been modified. Save the changes before quitting?",
                    "Das System „{}“ wurde geändert. Änderungen vor dem Beenden speichern?",
                    self.systeme.nom
                ));
                if let Some(c) = &self.chemin_courant {
                    ui.label(RichText::new(c.display().to_string()).monospace().color(COL_DOS_GRAY));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new(tr!("Enregistrer", "Save", "Speichern")).strong()).clicked() {
                        choix = 1;
                    }
                    if ui.button(tr!("Quitter sans enregistrer", "Quit without saving", "Ohne Speichern beenden")).clicked() {
                        choix = 2;
                    }
                    if ui.button(tr!("Annuler", "Cancel", "Abbrechen")).clicked() {
                        choix = 3;
                    }
                });
            });
        match choix {
            1 => {
                self.confirmer_fermeture = false;
                match self.chemin_courant.clone() {
                    Some(c) => {
                        if self.enregistrer_sous(&c) {
                            self.fermer_maintenant = true;
                        }
                    }
                    None => {
                        self.quitter_apres_enregistrement = true;
                        self.afficher_fichiers(fichiers::ModeFichiers::Enregistrer);
                    }
                }
            }
            2 => {
                self.confirmer_fermeture = false;
                self.fermer_maintenant = true;
            }
            3 => self.confirmer_fermeture = false,
            _ => {}
        }
    }

    /// Ouvre un fichier système : `.json` FreeOptical, ou `.TDS` / `.RLD` / `.DES` des programmes
    /// TDESIGN, LENSDES et RAYTRACE (Rutten et van Venrooij)
    /// Retourne vrai si un système ou un catalogue a été chargé.
    pub fn ouvrir_fichier(&mut self, chemin: &Path) -> bool {
        if est_catalogue_agf(chemin) {
            let (reussi, msg) = match crate::core::glass::importer_catalogue_agf(chemin, true) {
                Ok(nb) => (
                    true,
                    trf!(
                        "Catalogue {} importé : {} verres, disponibles dans la colonne Verre et à chaque démarrage.",
                        "Catalogue {} imported: {} glasses, available in the Glass column and at every start.",
                        "Katalog {} importiert: {} Gläser, verfügbar in der Spalte Glas und bei jedem Start.",
                        chemin.display(),
                        nb
                    ),
                ),
                Err(e) => (false, trf!("ÉCHEC de l'import : {}", "Import FAILED: {}", "Import FEHLGESCHLAGEN: {}", e)),
            };
            self.statut_message = msg.clone();
            self.bilan_import = Some((reussi, msg, Vec::new()));
            self.recalculer();
            return reussi;
        }
        if est_fichier_zemax(chemin) {
            return match importer_fichier_zemax(chemin) {
                Ok(import) => {
                    let msg = trf!(
                        "'{}' importé depuis {} ({} avertissement(s)).", "'{}' imported from {} ({} warning(s)).", "'{}' importiert aus {} ({} Warnung(en)).",
                        import.systeme.nom,
                        chemin.display(),
                        import.avertissements.len()
                    );
                    self.charger_systeme(import.systeme, msg.clone());
                    let mut lignes = import.avertissements;
                    lignes.insert(
                        0,
                        trf!(
                            "Focale paraxiale : {:.3} mm — F/{:.2}. Les solves de Zemax sont repris comme valeurs figées.",
                            "Paraxial focal length: {:.3} mm — F/{:.2}. Zemax solves are imported as frozen values.",
                            "Paraxiale Brennweite: {:.3} mm — F/{:.2}. Zemax-Solves werden als feste Werte übernommen.",
                            self.paraxial.focale_effl_mm,
                            self.paraxial.nombre_ouverture_fnum
                        ),
                    );
                    self.bilan_import = Some((true, msg, lignes));
                    true
                }
                Err(e) => {
                    self.statut_message = trf!("ÉCHEC de l'import : {e}", "Import FAILED: {e}", "Import FEHLGESCHLAGEN: {e}");
                    self.bilan_import = Some((false, self.statut_message.clone(), Vec::new()));
                    false
                }
            };
        }
        if est_fichier_teloptik(chemin) {
            return match importer_fichier_teloptik(chemin) {
                Ok(import) => {
                    let nom = import.systeme.nom.clone();
                    let msg = trf!(
                        "'{}' importé depuis {} ({} avertissement(s)).", "'{}' imported from {} ({} warning(s)).", "'{}' importiert aus {} ({} Warnung(en)).",
                        nom,
                        chemin.display(),
                        import.avertissements.len()
                    );
                    self.charger_systeme(import.systeme, msg.clone());
                    let focale = self.paraxial.focale_effl_mm;
                    let mut lignes = import.avertissements;
                    lignes.insert(
                        0,
                        trf!(
                            "Focale inscrite dans le fichier : {:.2} mm — focale paraxiale recalculée : {:.2} mm.", "Focal length in the file: {:.2} mm — recomputed paraxial focal length: {:.2} mm.", "Brennweite in der Datei: {:.2} mm — neu berechnete paraxiale Brennweite: {:.2} mm.",
                            import.focale_fichier_mm.abs(),
                            focale.abs()
                        ),
                    );
                    self.bilan_import = Some((true, msg, lignes));
                    true
                }
                Err(e) => {
                    self.statut_message = trf!("ÉCHEC de l'import : {e}", "Import FAILED: {e}", "Import FEHLGESCHLAGEN: {e}");
                    self.bilan_import = Some((false, self.statut_message.clone(), Vec::new()));
                    false
                }
            };
        }
        let resultat = std::fs::read_to_string(chemin)
            .map_err(|e| e.to_string())
            .and_then(|c| serde_json::from_str::<OpticalSystem>(&c).map_err(|e| e.to_string()));
        match resultat {
            Ok(sys) if sys.surfaces.len() >= 2 => {
                let msg = trf!("Système '{}' chargé depuis {}.", "System '{}' loaded from {}.", "System '{}' aus {} geladen.", sys.nom, chemin.display());
                self.charger_systeme(sys, msg);
                self.chemin_courant = Some(chemin.to_path_buf());
                return true;
            }
            Ok(_) => {
                self.statut_message = trf!(
                    "Fichier {} invalide : il faut au moins une surface et un plan image.", "Invalid file {}: at least one surface and an image plane are required.", "Ungültige Datei {}: mindestens eine Fläche und eine Bildebene sind nötig.",
                    chemin.display()
                )
            }
            Err(e) => self.statut_message = trf!("Ouverture de {} impossible : {e}", "Cannot open {}: {e}", "{} kann nicht geöffnet werden: {e}", chemin.display()),
        }
        self.bilan_import = Some((false, self.statut_message.clone(), Vec::new()));
        false
    }

    /// Change la langue de l'interface (titre de fenêtre compris) et l'enregistre
    pub fn changer_langue(&mut self, ctx: &Context, l: Langue) {
        i18n::definir_langue(l);
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(titre_fenetre()));
        self.statut_message = match i18n::enregistrer_preference(l) {
            Ok(()) => trf!("Langue : {}.", "Language: {}.", "Sprache: {}.", l.nom_natif()),
            Err(e) => trf!(
                "Langue : {} (choix non enregistré : {}).",
                "Language: {} (choice not saved: {}).",
                "Sprache: {} (Wahl nicht gespeichert: {}).",
                l.nom_natif(),
                e
            ),
        };
    }

    pub fn mise_au_point_paraxiale(&mut self) {
        let bfl = self.paraxial.tirage_bfl_mm;
        let n = self.systeme.surfaces.len();
        // Le tirage doit être compté dans le sens de propagation (négatif après un nombre impair de miroirs)
        if bfl.is_finite() && bfl * self.systeme.sens_propagation_image() > 0.1 && n >= 2 {
            self.systeme.surfaces[n - 2].epaisseur = bfl;
            self.recalculer();
            self.statut_message = trf!(
                "Mise au point paraxiale BFL effectuée : Tirage = {:.3} mm | Spot RMS = {:.2} µm", "Paraxial BFL focus done: back focus = {:.3} mm | Spot RMS = {:.2} µm", "Paraxiale Fokussierung (BFL) ausgeführt: Schnittweite = {:.3} mm | Spot RMS = {:.2} µm",
                bfl, self.spot.rayon_rms_um
            );
        } else {
            self.statut_message =
                tr!("Mise au point impossible : image paraxiale virtuelle ou à l'infini.", "Cannot focus: paraxial image is virtual or at infinity.", "Fokussierung unmöglich: paraxiales Bild virtuell oder im Unendlichen.").to_string();
        }
    }

    /// Supprime la surface sélectionnée, sauf le plan image (dernière surface)
    pub fn supprimer_surface_selectionnee(&mut self) {
        let n = self.systeme.surfaces.len();
        if n <= 2 || self.ligne_selectionnee + 1 >= n {
            self.statut_message =
                tr!("IMPOSSIBLE : le plan image et la dernière surface optique ne peuvent pas être supprimés.", "IMPOSSIBLE: the image plane and the last optical surface cannot be deleted.", "UNMÖGLICH: die Bildebene und die letzte optische Fläche können nicht gelöscht werden.")
                    .to_string();
            return;
        }
        self.systeme.surfaces.remove(self.ligne_selectionnee);
        self.systeme.surface_supprimee(self.ligne_selectionnee);
        self.recalculer();
        self.statut_message = tr!("Surface supprimée.", "Surface deleted.", "Fläche gelöscht.").to_string();
    }

    /// Exécute une étape de mise à jour hors du fil de l'interface (réseau, pkexec)
    fn lancer_tache_maj(
        &mut self,
        ctx: &Context,
        etat: EtatMaj,
        tache: impl FnOnce() -> EtatMaj + Send + 'static,
    ) {
        let (emetteur, recepteur) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = emetteur.send(tache());
            ctx.request_repaint();
        });
        self.etat_maj = etat;
        self.recepteur_maj = Some(recepteur);
        self.fenetre_maj = true;
    }

    /// Vérification discrète au démarrage puis toutes les 6 h : allume la pastille de mise à jour
    fn suivre_verification_maj(&mut self, ctx: &Context) {
        let maintenant = std::time::Instant::now();
        if self.verif_maj.is_none()
            && self.recepteur_maj.is_none()
            && self.prochaine_verif_maj.is_none_or(|t| maintenant >= t)
            && !matches!(self.etat_maj, EtatMaj::Installation(_) | EtatMaj::Installee(_))
        {
            let c = ctx.clone();
            self.verif_maj = maj::verification_discrete(move || c.request_repaint());
            self.prochaine_verif_maj = Some(maintenant + maj::INTERVALLE_VERIFICATION);
            ctx.request_repaint_after(maj::INTERVALLE_VERIFICATION);
            // Vérification désactivée : le bouton ne reste pas sur « Vérification… »
            if self.verif_maj.is_none() && matches!(self.etat_maj, EtatMaj::Recherche) {
                self.etat_maj = EtatMaj::Erreur(tr!("vérification automatique désactivée", "automatic check disabled", "automatische Prüfung deaktiviert").into());
            }
        }
        if let Some(r) = &self.verif_maj {
            match r.try_recv() {
                Ok(resultat) => {
                    self.verif_maj = None;
                    // Une recherche lancée à la main ou une installation garde la main
                    if self.recepteur_maj.is_none() && !matches!(self.etat_maj, EtatMaj::Installation(_) | EtatMaj::Installee(_)) {
                        match resultat {
                            Some(v) => {
                                if !matches!(&self.etat_maj, EtatMaj::Disponible(d) if d.version == v.version) {
                                    self.statut_message = trf!(
                                        "Nouvelle version v{} disponible : bouton Mise à jour en bas à droite.",
                                        "New version v{} available: Update button at the bottom right.",
                                        "Neue Version v{} verfügbar: Schaltfläche Update unten rechts.",
                                        v.version
                                    );
                                }
                                self.etat_maj = EtatMaj::Disponible(v);
                            }
                            None => self.etat_maj = EtatMaj::AJour,
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    // Pas de réseau : on ne sait pas, le bouton garde un texte neutre
                    self.verif_maj = None;
                    if self.recepteur_maj.is_none() && matches!(self.etat_maj, EtatMaj::Recherche) {
                        self.etat_maj = EtatMaj::Erreur(tr!("GitHub injoignable", "GitHub unreachable", "GitHub nicht erreichbar").into());
                    }
                }
            }
        }
    }

    /// Version publiée plus récente que celle-ci, connue par la vérification ou la recherche
    fn version_disponible(&self) -> Option<&str> {
        match &self.etat_maj {
            EtatMaj::Disponible(v) => Some(v.version.as_str()),
            _ => None,
        }
    }

    pub fn rechercher_mise_a_jour(&mut self, ctx: &Context) {
        if self.recepteur_maj.is_some() {
            self.fenetre_maj = true;
            return;
        }
        self.lancer_tache_maj(ctx, EtatMaj::Recherche, || match maj::rechercher() {
            Ok(Some(v)) => EtatMaj::Disponible(v),
            Ok(None) => EtatMaj::AJour,
            Err(e) => EtatMaj::Erreur(e),
        });
    }

    fn installer_mise_a_jour(&mut self, ctx: &Context, v: VersionDisponible) {
        let Some(deb) = v.deb else { return };
        let version = v.version;
        self.lancer_tache_maj(ctx, EtatMaj::Installation(version.clone()), move || {
            match maj::telecharger(&deb).and_then(|chemin| maj::installer(&chemin)) {
                Ok(()) => EtatMaj::Installee(version),
                Err(e) => EtatMaj::Erreur(e),
            }
        });
    }

    fn dessiner_fenetre_maj(&mut self, ctx: &Context) {
        if let Some(recepteur) = &self.recepteur_maj {
            match recepteur.try_recv() {
                Ok(etat) => {
                    self.statut_message = match &etat {
                        EtatMaj::AJour => trf!("FreeOptical v{} est à jour.", "FreeOptical v{} is up to date.", "FreeOptical v{} ist aktuell.", maj::VERSION_COURANTE),
                        EtatMaj::Disponible(v) => trf!("Mise à jour disponible : v{}", "Update available: v{}", "Update verfügbar: v{}", v.version),
                        EtatMaj::Installee(v) => {
                            trf!("FreeOptical v{v} installé : redémarrer pour l'utiliser.", "FreeOptical v{v} installed: restart to use it.", "FreeOptical v{v} installiert: zum Verwenden neu starten.")
                        }
                        EtatMaj::Erreur(e) => trf!("Mise à jour : {e}", "Update: {e}", "Update: {e}"),
                        _ => self.statut_message.clone(),
                    };
                    self.etat_maj = etat;
                    self.recepteur_maj = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.etat_maj = EtatMaj::Erreur(tr!("La tâche de mise à jour s'est interrompue.", "The update task stopped unexpectedly.", "Die Update-Aufgabe wurde unterbrochen.").into());
                    self.recepteur_maj = None;
                }
            }
        }
        if !self.fenetre_maj {
            return;
        }

        let mut ouverte = true;
        let mut action: Option<&str> = None;
        egui::Window::new(RichText::new(tr!(" Mise à jour de FreeOptical ", " FreeOptical update ", " FreeOptical-Update ")).monospace().strong())
            .open(&mut ouverte)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_min_width(380.0);
                ui.label(
                    RichText::new(trf!("Version installée : v{}", "Installed version: v{}", "Installierte Version: v{}", maj::VERSION_COURANTE))
                        .monospace(),
                );
                ui.add_space(6.0);
                match &self.etat_maj {
                    EtatMaj::Recherche => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr!("Recherche de la dernière version sur GitHub…", "Looking for the latest version on GitHub…", "Suche nach der neuesten Version auf GitHub…"));
                        });
                    }
                    EtatMaj::AJour => {
                        ui.label(RichText::new(tr!("FreeOptical est à jour.", "FreeOptical is up to date.", "FreeOptical ist aktuell.")).color(COL_DOS_GREEN));
                        ui.add_space(6.0);
                        if ui.button(tr!("Fermer", "Close", "Schließen")).clicked() {
                            action = Some("fermer");
                        }
                    }
                    EtatMaj::Disponible(v) => {
                        ui.label(
                            RichText::new(trf!("Nouvelle version disponible : v{}", "New version available: v{}", "Neue Version verfügbar: v{}", v.version))
                                .strong()
                                .color(COL_DOS_YELLOW),
                        );
                        ui.add_space(6.0);
                        let automatique = v.deb.is_some() && maj::installation_automatique_possible();
                        if !automatique {
                            ui.label(tr!("Installation automatique impossible ici : téléchargez le paquet depuis la page de la version.", "Automatic installation is not possible here: download the package from the release page.", "Automatische Installation hier nicht möglich: das Paket von der Versionsseite herunterladen."));
                        } else {
                            ui.label(tr!("Le mot de passe administrateur sera demandé pour installer le paquet.", "The administrator password will be asked to install the package.", "Zur Installation des Pakets wird das Administratorpasswort abgefragt."));
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if automatique && ui.button(tr!("Installer", "Install", "Installieren")).clicked() {
                                action = Some("installer");
                            }
                            if ui.button(tr!("Voir les nouveautés", "What's new", "Neuerungen ansehen")).clicked() {
                                ctx.open_url(egui::OpenUrl::new_tab(&v.page));
                            }
                            if ui.button(tr!("Plus tard", "Later", "Später")).clicked() {
                                action = Some("fermer");
                            }
                        });
                    }
                    EtatMaj::Installation(v) => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(trf!("Téléchargement et installation de la v{v}…", "Downloading and installing v{v}…", "v{v} wird heruntergeladen und installiert…"));
                        });
                        ui.label(tr!("Saisissez le mot de passe administrateur dans la fenêtre qui s'ouvre.", "Enter the administrator password in the window that opens.", "Das Administratorpasswort im sich öffnenden Fenster eingeben."));
                    }
                    EtatMaj::Installee(v) => {
                        ui.label(
                            RichText::new(trf!("FreeOptical v{v} est installé.", "FreeOptical v{v} is installed.", "FreeOptical v{v} ist installiert."))
                                .strong()
                                .color(COL_DOS_GREEN),
                        );
                        ui.label(tr!("Pensez à sauvegarder votre système avant de redémarrer.", "Remember to save your system before restarting.", "Vor dem Neustart das System speichern."));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button(tr!("Redémarrer FreeOptical", "Restart FreeOptical", "FreeOptical neu starten")).clicked() {
                                action = Some("relancer");
                            }
                            if ui.button(tr!("Plus tard", "Later", "Später")).clicked() {
                                action = Some("fermer");
                            }
                        });
                    }
                    EtatMaj::Erreur(e) => {
                        ui.label(RichText::new(e).color(COL_DOS_RED));
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button(tr!("Réessayer", "Retry", "Erneut versuchen")).clicked() {
                                action = Some("rechercher");
                            }
                            if ui.button(tr!("Page des versions", "Releases page", "Versionsseite")).clicked() {
                                ctx.open_url(egui::OpenUrl::new_tab(maj::PAGE_RELEASES));
                            }
                            if ui.button(tr!("Fermer", "Close", "Schließen")).clicked() {
                                action = Some("fermer");
                            }
                        });
                    }
                }
            });

        // Pendant le téléchargement et l'installation, la fenêtre reste ouverte
        if !ouverte && !matches!(self.etat_maj, EtatMaj::Installation(_)) {
            self.fenetre_maj = false;
        }
        match action {
            Some("fermer") => self.fenetre_maj = false,
            Some("rechercher") => self.rechercher_mise_a_jour(ctx),
            Some("installer") => {
                if let EtatMaj::Disponible(v) = self.etat_maj.clone() {
                    self.installer_mise_a_jour(ctx, v);
                }
            }
            Some("relancer") => match maj::relancer() {
                Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(e) => self.etat_maj = EtatMaj::Erreur(e),
            },
            _ => {}
        }
    }
}

impl eframe::App for FreeOpticalGuiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Croix de la fenêtre ou Fichier → Quitter : demander d'enregistrer un système modifié
        if self.fermer_maintenant {
            self.fermer_maintenant = false;
            self.fermeture_autorisee = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.fermeture_autorisee && self.est_modifie() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirmer_fermeture = true;
        }
        // Raccourcis clavier globaux
        let (ouvrir, enregistrer, enregistrer_sous) = ctx.input(|i| {
            let c = i.modifiers.command;
            (c && i.key_pressed(Key::O), c && !i.modifiers.shift && i.key_pressed(Key::S), c && i.modifiers.shift && i.key_pressed(Key::S))
        });
        // Annuler / Rétablir, sauf dans un champ de texte (qui a sa propre annulation)
        if !ctx.text_edit_focused() {
            let (annuler, retablir) = ctx.input_mut(|i| {
                let ctrl_z = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::Z);
                let ctrl_maj_z = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::Z);
                let ctrl_y = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::Y);
                // Le raccourci le plus long d'abord : Ctrl+Z accepterait aussi Ctrl+Maj+Z
                let retablir = i.consume_shortcut(&ctrl_maj_z) || i.consume_shortcut(&ctrl_y);
                (i.consume_shortcut(&ctrl_z), retablir)
            });
            if annuler {
                self.annuler();
            } else if retablir {
                self.retablir();
            }
            let suivante = ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, Key::A)));
            if suivante {
                self.configuration_suivante();
            }
        }
        if ouvrir {
            self.afficher_fichiers(fichiers::ModeFichiers::Ouvrir);
        } else if enregistrer {
            self.enregistrer();
        } else if enregistrer_sous {
            self.afficher_fichiers(fichiers::ModeFichiers::Enregistrer);
        }
        ctx.input(|i| {
            if i.modifiers.shift && i.key_pressed(Key::F1) {
                self.vue_active = ActiveView::EnergieEncerclee;
            } else if i.modifiers.shift && i.key_pressed(Key::F2) {
                self.vue_active = ActiveView::Chromatique;
            } else if i.modifiers.shift && i.key_pressed(Key::F3) {
                self.vue_active = ActiveView::Empreinte;
            } else if i.key_pressed(Key::F1) {
                self.vue_active = ActiveView::Coupe2D;
            } else if i.key_pressed(Key::F2) {
                self.vue_active = ActiveView::Filaire3D;
            } else if i.key_pressed(Key::F3) {
                self.vue_active = ActiveView::SpotDiagram;
            } else if i.key_pressed(Key::F4) {
                self.vue_active = ActiveView::AberrationSpherique;
            } else if i.key_pressed(Key::F5) {
                self.vue_active = ActiveView::CatalogueVerres;
            } else if i.key_pressed(Key::F6) {
                self.vue_active = ActiveView::FrontOnde;
            } else if i.key_pressed(Key::F7) {
                self.vue_active = ActiveView::Psf;
            } else if i.key_pressed(Key::F8) {
                self.vue_active = ActiveView::Ftm;
            } else if i.key_pressed(Key::F9) {
                self.vue_active = ActiveView::CourbesRayons;
            } else if i.key_pressed(Key::F10) {
                self.vue_active = ActiveView::CourbureChamp;
            } else if i.key_pressed(Key::F11) {
                self.vue_active = ActiveView::Seidel;
            } else if i.key_pressed(Key::F12) {
                self.vue_active = ActiveView::Spectre;
            }
        });

        // 1. Barre de menu supérieure style MS-DOS
        egui::Panel::top("barre_menu_dos")
            .frame(
                EguiFrame::new()
                    .fill(COL_DOS_BAR)
                    .inner_margin(Margin::symmetric(8, 4)),
            )
            .show(ui, |ui| {
                ui.visuals_mut().override_text_color = Some(Color32::BLACK);
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.label(
                        RichText::new(format!(" ◄ FREEOPTICAL v{} ► ", maj::VERSION_COURANTE))
                            .monospace()
                            .strong()
                            .color(COL_DOS_WHITE)
                            .background_color(Color32::from_rgb(0, 110, 120)),
                    );
                    if let Some(v) = self.version_disponible().map(str::to_string) {
                        let r = ui
                            .add(
                                egui::Button::new(
                                    RichText::new(trf!("     Nouvelle version v{} ", "     New version v{} ", "     Neue Version v{} ", v))
                                        .monospace()
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(Color32::from_rgb(190, 20, 20)),
                            )
                            .on_hover_text(tr!("Voir et installer la mise à jour", "See and install the update", "Update ansehen und installieren"));
                        // Pastille blanche à gauche du texte
                        let centre = egui::pos2(r.rect.left() + 13.0, r.rect.center().y);
                        ui.painter().circle(centre, 5.0, Color32::WHITE, Stroke::new(1.5, Color32::from_rgb(120, 0, 0)));
                        if r.clicked() {
                            self.fenetre_maj = true;
                        }
                    }
                    ui.add_space(8.0);

                    ui.menu_button(RichText::new(tr!(" Fichier ", " File ", " Datei ")).monospace().strong(), |ui| {
                        ui.visuals_mut().override_text_color = Some(COL_DOS_WHITE);
                        if ui.button(tr!("Nouveau système vierge", "New empty system", "Neues leeres System")).clicked() {
                            self.charger_systeme(
                                OpticalSystem::nouveau(tr!("Nouveau Système Optique", "New Optical System", "Neues optisches System"), LAMBDA_D_NM),
                                tr!("Nouveau système optique initialisé.", "New optical system created.", "Neues optisches System angelegt."),
                            );
                            ui.close();
                        }
                        if ui.button(tr!("Ouvrir…   (Ctrl+O)", "Open…   (Ctrl+O)", "Öffnen…   (Strg+O)")).clicked() {
                            self.afficher_fichiers(fichiers::ModeFichiers::Ouvrir);
                            ui.close();
                        }
                        if ui.button(tr!("Enregistrer   (Ctrl+S)", "Save   (Ctrl+S)", "Speichern   (Strg+S)")).clicked() {
                            self.enregistrer();
                            ui.close();
                        }
                        if ui.button(tr!("Enregistrer sous…   (Ctrl+Maj+S)", "Save as…   (Ctrl+Shift+S)", "Speichern unter…   (Strg+Umschalt+S)")).clicked() {
                            self.afficher_fichiers(fichiers::ModeFichiers::Enregistrer);
                            ui.close();
                        }
                        ui.menu_button(tr!("Exporter", "Export", "Exportieren"), |ui| {
                            let choix = [
                                (export::TypeExport::Fiche, tr!("Fiche du système et plans des pièces (PDF)…", "System sheet and part drawings (PDF)…", "Systemdatenblatt und Teilezeichnungen (PDF)…")),
                                (export::TypeExport::Dxf, tr!("Coupe des lentilles et miroirs pour la CAO (DXF)…", "Section of lenses and mirrors for CAD (DXF)…", "Schnitt der Linsen und Spiegel für CAD (DXF)…")),
                                (export::TypeExport::Zemax, tr!("Système pour Zemax OpticStudio (.zmx)…", "System for Zemax OpticStudio (.zmx)…", "System für Zemax OpticStudio (.zmx)…")),
                                (export::TypeExport::Image, tr!("Vue affichée en image (PNG)…", "Displayed view as an image (PNG)…", "Angezeigte Ansicht als Bild (PNG)…")),
                            ];
                            for (t, libelle) in choix {
                                if ui.button(libelle).clicked() {
                                    self.afficher_fichiers(fichiers::ModeFichiers::Exporter(t));
                                    ui.close();
                                }
                            }
                        });
                        ui.separator();
                        ui.menu_button(tr!("Exemples", "Examples", "Beispiele"), |ui| {
                            if ui
                                .button(tr!("Doublet Fraunhofer 100 mm (BK7/F2)", "Fraunhofer doublet 100 mm (BK7/F2)", "Fraunhofer-Achromat 100 mm (BK7/F2)"))
                                .clicked()
                            {
                                self.charger_systeme(
                                    OpticalSystem::doublet_achromatique_defaut(),
                                    tr!("Doublet Achromatique Fraunhofer 100mm chargé.", "Fraunhofer Achromatic Doublet 100mm loaded.", "Fraunhofer-Achromat 100mm geladen."),
                                );
                                ui.close();
                            }
                            if ui
                                .button(tr!("Interféromètre de Bath (laser He-Ne 632,8 nm)", "Bath interferometer (He-Ne laser 632.8 nm)", "Bath-Interferometer (He-Ne-Laser 632,8 nm)"))
                                .clicked()
                            {
                                self.charger_systeme(
                                    creer_interferometre_bath(),
                                    tr!(
                                        "Miroir au centre de courbure (montage de Bath) chargé : interférogramme dans Outils > Interféromètre de Bath.",
                                        "Mirror at centre of curvature (Bath set-up) loaded: interferogram in Tools > Bath interferometer.",
                                        "Spiegel im Krümmungsmittelpunkt (Bath-Aufbau) geladen: Interferogramm unter Werkzeuge > Bath-Interferometer."
                                    ),
                                );
                                ui.close();
                            }
                            if ui
                                .button(tr!("Singlet asphérique F/2 (LAK9)", "Aspheric singlet F/2 (LAK9)", "Asphärische Einzellinse F/2 (LAK9)"))
                                .clicked()
                            {
                                self.charger_systeme(
                                    creer_singlet_aspherique(),
                                    tr!("Singlet Asphérique F/2 (LAK9) chargé.", "Aspheric Singlet F/2 (LAK9) loaded.", "Asphärische Einzellinse F/2 (LAK9) geladen."),
                                );
                                ui.close();
                            }
                            if ui
                                .button(tr!("Télescope Cassegrain (miroirs)", "Cassegrain telescope (mirrors)", "Cassegrain-Teleskop (Spiegel)"))
                                .clicked()
                            {
                                self.charger_systeme(
                                    creer_telescope_cassegrain(),
                                    tr!("Télescope Cassegrain à miroirs chargé.", "Cassegrain mirror telescope loaded.", "Cassegrain-Spiegelteleskop geladen."),
                                );
                                ui.close();
                            }
                            if ui
                                .button(tr!("Spectrographe à réseau", "Grating spectrograph", "Gitterspektrograph"))
                                .clicked()
                            {
                                self.charger_systeme(
                                    crate::core::presets::creer_spectrographe_reseau(),
                                    tr!("Spectrographe à réseau chargé : vue F12.", "Grating spectrograph loaded: view F12.", "Gitterspektrograph geladen: Ansicht F12."),
                                );
                                self.vue_active = ActiveView::Spectre;
                                ui.close();
                            }
                            if ui.button(tr!("Lunette 100 mm : infini et objet à 5 m (2 configurations)", "100 mm refractor: infinity and object at 5 m (2 configurations)", "100-mm-Refraktor: unendlich und Objekt in 5 m (2 Konfigurationen)")).clicked() {
                                self.charger_systeme(
                                    crate::core::presets::creer_lunette_deux_mises_au_point(),
                                    tr!(
                                        "Lunette à deux configurations chargée : Ctrl+A ou la liste en haut pour changer, Édition > Configurations multiples pour les voir.",
                                        "Two-configuration refractor loaded: Ctrl+A or the list at the top to switch, Edit > Multiple configurations to see them.",
                                        "Refraktor mit zwei Konfigurationen geladen: Strg+A oder die Liste oben zum Wechseln, Bearbeiten > Mehrfachkonfigurationen zum Ansehen."
                                    ),
                                );
                                ui.close();
                            }
                        });
                        ui.separator();
                        if ui.button(tr!("Quitter", "Quit", "Beenden")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });

                    ui.menu_button(RichText::new(tr!(" Édition ", " Edit ", " Bearbeiten ")).monospace().strong(), |ui| {
                        ui.visuals_mut().override_text_color = Some(COL_DOS_WHITE);
                        if ui
                            .add_enabled(self.historique.peut_annuler(&self.systeme), egui::Button::new(tr!("Annuler   (Ctrl+Z)", "Undo   (Ctrl+Z)", "Rückgängig   (Strg+Z)")))
                            .clicked()
                        {
                            self.annuler();
                            ui.close();
                        }
                        if ui
                            .add_enabled(self.historique.peut_refaire(), egui::Button::new(tr!("Rétablir   (Ctrl+Y)", "Redo   (Ctrl+Y)", "Wiederherstellen   (Strg+Y)")))
                            .clicked()
                        {
                            self.retablir();
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr!("Insérer une surface avant la sélection", "Insert a surface before the selection", "Fläche vor der Auswahl einfügen")).clicked() {
                            let mut s =
                                Surface::nouvelle(SurfaceType::Spherique, 100.0, 5.0, "BK7", 15.0);
                            s.commentaire = tr!("Nouvelle Surface", "New Surface", "Neue Fläche").to_string();
                            let idx = self.ligne_selectionnee.min(self.systeme.surfaces.len());
                            self.systeme.surfaces.insert(idx, s);
                            self.systeme.surface_inseree(idx);
                            self.recalculer();
                            ui.close();
                        }
                        if ui
                            .button(tr!("Ajouter une surface avant le Plan Image", "Add a surface before the Image Plane", "Fläche vor der Bildebene hinzufügen"))
                            .clicked()
                        {
                            let mut s =
                                Surface::nouvelle(SurfaceType::Spherique, 100.0, 10.0, "AIR", 15.0);
                            s.commentaire = tr!("Dioptre Ajouté", "Added Surface", "Hinzugefügte Fläche").to_string();
                            let idx = self.systeme.surfaces.len().saturating_sub(1);
                            self.systeme.surfaces.insert(idx, s);
                            self.systeme.surface_inseree(idx);
                            self.ligne_selectionnee = idx;
                            self.recalculer();
                            ui.close();
                        }
                        if ui.button(tr!("Supprimer la surface sélectionnée", "Delete the selected surface", "Ausgewählte Fläche löschen")).clicked() {
                            self.supprimer_surface_selectionnee();
                            ui.close();
                        }
                        if ui.button(tr!("Définir comme Diaphragme (STOP)", "Set as aperture stop (STOP)", "Als Aperturblende setzen (STOP)")).clicked() {
                            for (i, s) in self.systeme.surfaces.iter_mut().enumerate() {
                                s.est_diaphragme = i == self.ligne_selectionnee;
                            }
                            self.recalculer();
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .button(tr!(
                                "Paramètres du système (objet, ouverture, champs, longueurs d'onde)…",
                                "System settings (object, aperture, fields, wavelengths)…",
                                "Systemeinstellungen (Objekt, Öffnung, Felder, Wellenlängen)…"
                            ))
                            .clicked()
                        {
                            self.fenetre_systeme = true;
                            ui.close();
                        }
                        if ui
                            .button(tr!(
                                "Configurations multiples (mises au point, objets, réglages)…   (Ctrl+A : suivante)",
                                "Multiple configurations (focus, objects, settings)…   (Ctrl+A: next)",
                                "Mehrfachkonfigurationen (Fokus, Objekte, Einstellungen)…   (Strg+A: nächste)"
                            ))
                            .clicked()
                        {
                            self.ouvrir_configurations();
                            ui.close();
                        }
                    });

                    ui.menu_button(RichText::new(tr!(" Analyse ", " Analysis ", " Analyse ")).monospace().strong(), |ui| {
                        ui.visuals_mut().override_text_color = Some(COL_DOS_WHITE);
                        if ui.button(tr!("F1 : Coupe Transversale 2D Vectorielle", "F1: 2D Vector Cross Section", "F1: 2D-Vektorschnitt")).clicked() {
                            self.vue_active = ActiveView::Coupe2D;
                            ui.close();
                        }
                        if ui
                            .button(tr!("F2 : Projection 3D Isométrique Filaire & Solide", "F2: 3D Isometric Wireframe & Solid View", "F2: Isometrische 3D-Draht- & Volumenansicht"))
                            .clicked()
                        {
                            self.vue_active = ActiveView::Filaire3D;
                            ui.close();
                        }
                        if ui
                            .button(tr!("F3 : Spot Diagram Polychromatique & Airy", "F3: Polychromatic Spot Diagram & Airy", "F3: Polychromatisches Spotdiagramm & Airy"))
                            .clicked()
                        {
                            self.vue_active = ActiveView::SpotDiagram;
                            ui.close();
                        }
                        if ui
                            .button(tr!("F4 : Aberration Sphérique Longitudinale (LSA)", "F4: Longitudinal Spherical Aberration (LSA)", "F4: Longitudinale sphärische Aberration (LSA)"))
                            .clicked()
                        {
                            self.vue_active = ActiveView::AberrationSpherique;
                            ui.close();
                        }
                        if ui.button(tr!("F5 : Catalogue de Verres Optiques", "F5: Optical Glass Catalogue", "F5: Optischer Glaskatalog")).clicked() {
                            self.vue_active = ActiveView::CatalogueVerres;
                            ui.close();
                        }
                        ui.separator();
                        if ui
                            .button(tr!(
                                "F6 : Front d'onde (OPD), Zernike & Strehl",
                                "F6: Wavefront (OPD), Zernike & Strehl",
                                "F6: Wellenfront (OPD), Zernike & Strehl"
                            ))
                            .clicked()
                        {
                            self.vue_active = ActiveView::FrontOnde;
                            ui.close();
                        }
                        if ui
                            .button(tr!(
                                "F7 : Tache image de diffraction (PSF)",
                                "F7: Diffraction point spread function (PSF)",
                                "F7: Beugungs-Punktbildfunktion (PSF)"
                            ))
                            .clicked()
                        {
                            self.vue_active = ActiveView::Psf;
                            ui.close();
                        }
                        if ui
                            .button(tr!(
                                "F8 : Fonction de transfert de modulation (FTM)",
                                "F8: Modulation transfer function (MTF)",
                                "F8: Modulationsübertragungsfunktion (MTF)"
                            ))
                            .clicked()
                        {
                            self.vue_active = ActiveView::Ftm;
                            ui.close();
                        }
                    });

                    ui.menu_button(RichText::new(tr!(" Outils ", " Tools ", " Werkzeuge ")).monospace().strong(), |ui| {
                        ui.visuals_mut().override_text_color = Some(COL_DOS_WHITE);
                        if ui
                            .button(tr!("Optimiser le système (Damped Least Squares - DLS)", "Optimize the system (Damped Least Squares - DLS)", "System optimieren (Damped Least Squares - DLS)"))
                            .clicked()
                        {
                            self.ouvrir_optimisation();
                            ui.close();
                        }
                        if ui
                            .button(tr!("Tolérancement (sensibilités, Monte-Carlo)…", "Tolerancing (sensitivities, Monte Carlo)…", "Tolerierung (Empfindlichkeiten, Monte-Carlo)…"))
                            .clicked()
                        {
                            self.ouvrir_tolerancement();
                            ui.close();
                        }
                        if ui
                            .button(tr!("Mise au point paraxiale automatique (Tirage BFL)", "Automatic paraxial focus (BFL)", "Automatische paraxiale Fokussierung (Schnittweite BFL)"))
                            .clicked()
                        {
                            self.mise_au_point_paraxiale();
                            ui.close();
                        }
                        if ui
                            .button(tr!("Interféromètre de Bath (simulation, analyse de photos)…", "Bath interferometer (simulation, photo analysis)…", "Bath-Interferometer (Simulation, Fotoauswertung)…"))
                            .clicked()
                        {
                            self.bath.ouverte = true;
                            ui.close();
                        }
                        ui.separator();
                        if ui.button(tr!("Rechercher une mise à jour…", "Check for updates…", "Nach Updates suchen…")).clicked() {
                            self.rechercher_mise_a_jour(&ctx);
                            ui.close();
                        }
                    });

                    ui.menu_button(
                        RichText::new(tr!(" Langue ", " Language ", " Sprache ")).monospace().strong(),
                        |ui| {
                            ui.visuals_mut().override_text_color = Some(COL_DOS_WHITE);
                            for l in Langue::TOUTES {
                                if ui
                                    .radio(i18n::langue() == l, l.nom_natif())
                                    .clicked()
                                {
                                    self.changer_langue(&ctx, l);
                                    ui.close();
                                }
                            }
                        },
                    );

                    ui.separator();
                    self.selecteur_configuration(ui);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(tr!(" Optimiser DLS ", " Optimize DLS ", " DLS optimieren "))
                                    .monospace()
                                    .strong()
                                    .color(COL_DOS_GREEN),
                            )
                            .fill(Color32::from_rgb(0, 80, 110)),
                        )
                        .clicked()
                    {
                        self.ouvrir_optimisation();
                    }
                });
            });

        // 2. Barre de statut inférieure style MS-DOS
        egui::Panel::bottom("barre_statut_dos")
            .frame(
                EguiFrame::new()
                    .fill(COL_DOS_BAR)
                    .inner_margin(Margin::symmetric(8, 3)),
            )
            .show(ui, |ui| {
                // Bouton de mise à jour calé à droite, toujours visible quelle que soit la largeur
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (libelle, couleur, fond) = self.etat_maj.bouton();
                    let aide = match &self.etat_maj {
                        EtatMaj::Disponible(v) => trf!(
                            "Version v{} disponible (installée : v{}) : cliquer pour l'installer",
                            "Version v{} available (installed: v{}): click to install it",
                            "Version v{} verfügbar (installiert: v{}): zum Installieren klicken",
                            v.version,
                            maj::VERSION_COURANTE
                        ),
                        EtatMaj::AJour => trf!(
                            "FreeOptical v{} est la dernière version publiée : cliquer pour revérifier",
                            "FreeOptical v{} is the latest published version: click to check again",
                            "FreeOptical v{} ist die neueste veröffentlichte Version: zum erneuten Prüfen klicken",
                            maj::VERSION_COURANTE
                        ),
                        _ => tr!("Rechercher et installer la dernière version publiée sur GitHub", "Find and install the latest version published on GitHub", "Neueste auf GitHub veröffentlichte Version suchen und installieren").to_string(),
                    };
                    let bouton = ui
                        .add(egui::Button::new(RichText::new(libelle).monospace().strong().color(couleur)).fill(fond))
                        .on_hover_text(aide);
                    if self.version_disponible().is_some() {
                        pastille(ui, bouton.rect);
                    }
                    if bouton.clicked() {
                        self.rechercher_mise_a_jour(&ctx);
                    }
                    ui.separator();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(
                                tr!(" Souris: Glisser=Pivoter/Déplacer | Molette=Zoom | Clic LDE=Éditer ", " Mouse: Drag=Rotate/Pan | Wheel=Zoom | Click LDE=Edit ", " Maus: Ziehen=Drehen/Verschieben | Rad=Zoom | Klick LDE=Bearbeiten "),
                            )
                            .monospace()
                            .strong()
                            .color(Color32::BLACK),
                        );
                        ui.separator();
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.statut_message)
                                    .monospace()
                                    .strong()
                                    .color(Color32::from_rgb(0, 30, 120)),
                            )
                            .truncate(),
                        );
                    });
                });
            });

        // 3. Panneau supérieur : Éditeur de Données de Lentilles (LDE) + Bilan Paraxial
        egui::Panel::top("panneau_lde_haut")
            .resizable(true)
            .default_size(315.0)
            .min_size(175.0)
            .frame(
                EguiFrame::new()
                    .fill(COL_DOS_BG)
                    .inner_margin(Margin::symmetric(8, 6)),
            )
            .show(ui, |ui| {
                // Panneaux imbriqués plutôt que ui.columns : egui laisse un contenu trop large
                // déborder de sa colonne, et les deux cadres se chevauchaient
                egui::Panel::right("panneau_bilan")
                    .resizable(true)
                    .default_size(440.0)
                    .min_size(320.0)
                    .frame(EguiFrame::new().fill(COL_DOS_BG).inner_margin(Margin {
                        left: 8,
                        ..Default::default()
                    }))
                    .show(ui, |ui| self.dessiner_bilan_paraxial(ui));
                egui::CentralPanel::default()
                    .frame(EguiFrame::new().fill(COL_DOS_BG))
                    .show(ui, |ui| self.dessiner_lde_interactif(ui));
            });

        // 4. Zone centrale : Canevas Graphique Vectoriel Haute Résolution 2D / 3D / Analyses
        egui::CentralPanel::default()
            .frame(
                EguiFrame::new()
                    .fill(COL_DOS_BG)
                    .inner_margin(Margin::symmetric(8, 6)),
            )
            .show(ui, |ui| {
                // Onglets des vues (F1 à F12, Maj+F1 à Maj+F3)
                ui.horizontal_wrapped(|ui| {
                    for (k, vue) in ActiveView::TOUTES.into_iter().enumerate() {
                        let actif = self.vue_active == vue;
                        let btn = egui::Button::new(
                            RichText::new(format!(" {} {} ", ActiveView::raccourci(k), vue.libelle_court()))
                                .monospace()
                                .strong()
                                .color(if actif { COL_DOS_YELLOW } else { Color32::BLACK }),
                        )
                        .fill(if actif {
                            Color32::from_rgb(0, 70, 150)
                        } else {
                            Color32::from_rgb(170, 175, 185)
                        });
                        if ui.add(btn).clicked() {
                            self.vue_active = vue;
                        }
                    }
                });
                ui.add_space(4.0);
                let rect_vue = ui.scope(|ui| cadre_dos(ui, self.vue_active.titre(), |ui| match self.vue_active {
                    ActiveView::Coupe2D => self.dessiner_canevas_2d(ui),
                    ActiveView::Filaire3D => self.dessiner_canevas_3d(ui),
                    ActiveView::SpotDiagram => self.dessiner_canevas_spot(ui),
                    ActiveView::AberrationSpherique => self.dessiner_canevas_lsa(ui),
                    ActiveView::CatalogueVerres => self.dessiner_table_verres(ui),
                    ActiveView::FrontOnde => self.dessiner_front_onde(ui),
                    ActiveView::Psf => self.dessiner_psf(ui),
                    ActiveView::Ftm => self.dessiner_ftm(ui),
                    ActiveView::CourbesRayons => self.dessiner_courbes_rayons(ui),
                    ActiveView::CourbureChamp => self.dessiner_courbure_champ(ui),
                    ActiveView::Seidel => self.dessiner_seidel(ui),
                    ActiveView::Spectre => self.dessiner_spectre(ui),
                    ActiveView::EnergieEncerclee => self.dessiner_energie(ui),
                    ActiveView::Chromatique => self.dessiner_chromatique(ui),
                    ActiveView::Empreinte => self.dessiner_empreinte(ui),
                }))
                .response
                .rect;
                self.export.rect_vue = Some(rect_vue);
            });

        // Pendant la capture d'une vue, les fenêtres flottantes sont masquées (quelques images)
        if !self.export.capture_en_cours() {
            self.dessiner_fenetre_maj(&ctx);
            self.dessiner_fenetre_fichiers(&ctx);
            self.dessiner_confirmation_fermeture(&ctx);
            self.dessiner_fenetre_optimisation(&ctx);
            self.dessiner_fenetre_tolerancement(&ctx);
            self.dessiner_fenetre_systeme(&ctx);
            self.dessiner_fenetre_configurations(&ctx);
            self.dessiner_fenetre_bath(&ctx);
        }
        self.suivre_export(&ctx);

        // Glisser-déposer d'un fichier système (.json, .zmx, .TDS, .RLD, .DES) sur la fenêtre
        let depose = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| {
            let p = f.path();
            (!p.as_os_str().is_empty()).then(|| p.to_path_buf())
        }));
        if let Some(chemin) = depose.as_ref().filter(|c| bath::est_image(c)) {
            self.bath.ouvrir_photo(chemin);
        } else if let Some(chemin) = depose {
            self.ouvrir_fichier(&chemin);
            if est_fichier_teloptik(&chemin) || est_fichier_zemax(&chemin) || est_catalogue_agf(&chemin) {
                // Bilan de l'import (avertissements) dans la fenêtre Ouvrir
                self.mode_fichiers = fichiers::ModeFichiers::Ouvrir;
                self.fenetre_import = true;
            }
        }

        // Annuler / Rétablir : une modification devient une étape quand le geste est fini
        self.suivre_verification_maj(&ctx);
        // Les modifications faites dans le LDE vont dans la colonne de la configuration active
        self.systeme.capturer_configuration();
        let geste_en_cours = ctx.input(|i| i.pointer.any_down()) || ctx.text_edit_focused();
        self.historique.suivre(&self.systeme, geste_en_cours);
    }
}

/// Couleur d'une configuration superposée dans la coupe 2D (hors de celles de l'active)
fn couleur_configuration(rang: usize) -> Color32 {
    const COULEURS: [Color32; 6] = [
        Color32::from_rgb(255, 140, 0),
        Color32::from_rgb(255, 110, 170),
        Color32::from_rgb(170, 140, 255),
        Color32::from_rgb(255, 80, 80),
        Color32::from_rgb(210, 180, 90),
        Color32::from_rgb(120, 200, 255),
    ];
    COULEURS[rang % COULEURS.len()]
}

/// Pastille rouge en haut à droite d'un bouton (mise à jour disponible)
fn pastille(ui: &egui::Ui, rect: egui::Rect) {
    let centre = egui::pos2(rect.right() - 9.0, rect.center().y);
    ui.painter().circle(centre, 6.0, Color32::from_rgb(230, 20, 20), Stroke::new(1.5, Color32::WHITE));
}

/// Encadre un composant dans un panneau à double bordure jaune/blanche style MS-DOS
fn cadre_dos(ui: &mut egui::Ui, titre: &str, contenu: impl FnOnce(&mut egui::Ui)) {
    EguiFrame::new()
        .fill(COL_DOS_PANEL)
        .stroke(Stroke::new(2.0, COL_DOS_YELLOW))
        .corner_radius(CornerRadius::ZERO)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(ui.available_height());
            ui.add(
                egui::Label::new(
                    RichText::new(format!("╔══ {} ══╗", titre))
                        .monospace()
                        .strong()
                        .color(COL_DOS_YELLOW),
                )
                .truncate(),
            );
            ui.separator();
            contenu(ui);
        });
}

impl FreeOpticalGuiApp {
    fn dessiner_lde_interactif(&mut self, ui: &mut egui::Ui) {
        let mut modifie = false;
        let mut titre = trf!(
            "ÉDITEUR DE DONNÉES DE LENTILLES (LDE) — {}", "LENS DATA EDITOR (LDE) — {}", "LINSENDATEN-EDITOR (LDE) — {}",
            self.systeme.nom
        );
        let nb_configs = self.systeme.nb_configurations();
        if nb_configs > 1 {
            let k = self.systeme.configurations.active;
            titre = format!("{titre} — CONFIG {}/{nb_configs} : {}", k + 1, self.systeme.configurations.nom(k));
        }

        cadre_dos(ui, &titre, |ui| {
            ui.horizontal(|ui| {
                if ui.button(tr!("+ Insérer Surface", "+ Insert Surface", "+ Fläche einfügen")).clicked() {
                    let mut s =
                        Surface::nouvelle(SurfaceType::Spherique, 100.0, 5.0, "BK7", 15.0);
                    s.commentaire = tr!("Nouvelle Surface", "New Surface", "Neue Fläche").to_string();
                    let idx = self.ligne_selectionnee.min(self.systeme.surfaces.len());
                    self.systeme.surfaces.insert(idx, s);
                    self.systeme.surface_inseree(idx);
                    modifie = true;
                }
                if ui.button(tr!("- Supprimer Surface", "- Delete Surface", "- Fläche löschen")).clicked() {
                    self.supprimer_surface_selectionnee();
                }
                if ui.button(tr!("Définir STOP", "Set STOP", "STOP setzen")).clicked() {
                    for (i, s) in self.systeme.surfaces.iter_mut().enumerate() {
                        s.est_diaphragme = i == self.ligne_selectionnee;
                    }
                    modifie = true;
                }
            });
            ui.add_space(4.0);

            // Coefficients asphériques pairs de la surface sélectionnée
            let idx_sel = self
                .ligne_selectionnee
                .min(self.systeme.surfaces.len().saturating_sub(1));
            if let Some(surf) = self.systeme.surfaces.get_mut(idx_sel) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(trf!("Asphérique surf. #{:02} :", "Aspheric surf. #{:02}:", "Asphäre Fl. #{:02}:", idx_sel + 1))
                            .monospace()
                            .strong()
                            .color(COL_DOS_YELLOW),
                    );
                    let sd = surf.semi_diametre.max(0.1);
                    for (i, nom) in ["A4", "A6", "A8", "A10"].into_iter().enumerate() {
                        let puissance = (2 * i + 4) as i32;
                        // On édite la contribution du terme à la flèche au bord (mm) : les coefficients
                        // (1e-7 à 1e-18) seraient sinon arrondis à 15 décimales par le glisser d'egui
                        let echelle = sd.powi(puissance);
                        let mut fleche_bord = surf.aspheriques[i] * echelle;
                        ui.label(RichText::new(nom).monospace().color(COL_DOS_CYAN));
                        let reponse = ui
                            .add(
                                egui::DragValue::new(&mut fleche_bord)
                                    .speed(1e-4)
                                    .custom_formatter(move |v, _| format!("{:+.4e}", v / echelle))
                                    .custom_parser(move |t| {
                                        t.trim()
                                            .replace(',', ".")
                                            .parse::<f64>()
                                            .ok()
                                            .map(|a| a * echelle)
                                    }),
                            )
                            .on_hover_text(trf!(
                                "Coefficient {} (terme en r^{}) en mm^-{}.\nGlisser : 0,1 µm de flèche au bord par pixel.\nCliquer pour saisir (ex. 2.1e-7).\nFlèche ajoutée au bord : {:+.4} µm", "Coefficient {} (r^{} term) in mm^-{}.\nDrag: 0.1 µm of edge sag per pixel.\nClick to type a value (e.g. 2.1e-7).\nSag added at the edge: {:+.4} µm", "Koeffizient {} (Term in r^{}) in mm^-{}.\nZiehen: 0,1 µm Pfeilhöhe am Rand pro Pixel.\nKlicken zur Eingabe (z. B. 2.1e-7).\nZusätzliche Pfeilhöhe am Rand: {:+.4} µm",
                                nom,
                                puissance,
                                puissance - 1,
                                fleche_bord * 1000.0
                            ));
                        if reponse.changed() {
                            surf.aspheriques[i] = fleche_bord / echelle;
                            // Les coefficients ne sont pris en compte que par le type ASPHERIQUE
                            if surf.type_surface != SurfaceType::Aspherique {
                                surf.type_surface = SurfaceType::Aspherique;
                            }
                            modifie = true;
                        }
                    }
                    if surf.type_surface != SurfaceType::Aspherique {
                        ui.label(
                            RichText::new(tr!("(inactifs : modifier un coefficient passe en ASPHERIQUE)", "(inactive: changing a coefficient switches to ASPHERIC)", "(inaktiv: Ändern eines Koeffizienten schaltet auf ASPHÄRISCH)"))
                                .monospace()
                                .color(COL_DOS_GRAY),
                        );
                    }
                });
                ui.add_space(2.0);
                // Position, obstruction et réseau de la surface sélectionnée
                let surf = &mut self.systeme.surfaces[idx_sel];
                ui.horizontal_wrapped(|ui| {
                    let mut champ = |ui: &mut egui::Ui, libelle: &str, v: &mut f64, pas: f64, aide: &str| {
                        ui.label(RichText::new(libelle).monospace().color(COL_DOS_CYAN));
                        if ui
                            .add(egui::DragValue::new(v).speed(pas).max_decimals(4))
                            .on_hover_text(aide)
                            .changed()
                        {
                            modifie = true;
                        }
                    };
                    champ(ui, tr!("Décentr. X", "Decenter X", "Dezentr. X"), &mut surf.decentrement[0], 0.1, tr!("Décentrement du sommet en X (mm)", "Vertex decenter in X (mm)", "Dezentrierung des Scheitels in X (mm)"));
                    champ(ui, "Y", &mut surf.decentrement[1], 0.1, tr!("Décentrement du sommet en Y (mm)", "Vertex decenter in Y (mm)", "Dezentrierung des Scheitels in Y (mm)"));
                    champ(ui, tr!("Incl. X°", "Tilt X°", "Kipp. X°"), &mut surf.inclinaison_deg[0], 0.1, tr!("Rotation autour de X (degrés)", "Rotation about X (degrees)", "Drehung um X (Grad)"));
                    champ(ui, "Y°", &mut surf.inclinaison_deg[1], 0.1, tr!("Rotation autour de Y, après X (degrés)", "Rotation about Y, after X (degrees)", "Drehung um Y, nach X (Grad)"));
                    if surf.est_coupure() {
                        champ(ui, "Z°", &mut surf.inclinaison_z_deg, 0.1, tr!("Rotation autour du nouvel axe Z, après X et Y (degrés)", "Rotation about the new Z axis, after X and Y (degrees)", "Drehung um die neue Z-Achse, nach X und Y (Grad)"));
                    }
                    champ(ui, tr!("Obstr. r", "Obstr. r", "Obstr. r"), &mut surf.rayon_obstruction, 0.1, tr!("Rayon de l'obstruction centrale (mm)", "Central obstruction radius (mm)", "Radius der zentralen Obstruktion (mm)"));
                    champ(ui, tr!("Rect. ½X", "Rect. ½X", "Rechteck ½X"), &mut surf.ouverture_rect[0], 0.1, tr!("Ouverture rectangulaire : demi-largeur selon X local (mm, 0 = ouverture ronde)", "Rectangular aperture: half-width along local X (mm, 0 = round aperture)", "Rechteckige Öffnung: halbe Breite entlang lokalem X (mm, 0 = runde Öffnung)"));
                    champ(ui, "½Y", &mut surf.ouverture_rect[1], 0.1, tr!("Ouverture rectangulaire : demi-largeur selon Y local (mm, 0 = ouverture ronde)", "Rectangular aperture: half-width along local Y (mm, 0 = round aperture)", "Rechteckige Öffnung: halbe Breite entlang lokalem Y (mm, 0 = runde Öffnung)"));
                    champ(ui, tr!("Ép. pièce", "Part thk.", "Teildicke"), &mut surf.epaisseur_piece_mm, 0.1, tr!("Épaisseur au centre du miroir ou du réseau (mm), pour le dessin seulement ; 0 = automatique", "Centre thickness of the mirror or grating (mm), for the drawing only; 0 = automatic", "Mittendicke des Spiegels oder Gitters (mm), nur für die Zeichnung; 0 = automatisch"));
                    champ(ui, tr!("Réseau tr/mm", "Grating l/mm", "Gitter L/mm"), &mut surf.reseau_traits_mm, 1.0, tr!("Traits par mm (0 = pas de réseau), traits parallèles à X local", "Lines per mm (0 = no grating), lines parallel to local X", "Linien pro mm (0 = kein Gitter), Linien parallel zu lokalem X"));
                    if surf.reseau_traits_mm != 0.0 {
                        champ(ui, tr!("Blaze°", "Blaze°", "Blaze°"), &mut surf.reseau_blaze_deg, 0.1, tr!("Angle de blaze d'un réseau en réflexion (degrés, 0 = non renseigné) : facettes inclinées vers +Y local, un angle positif favorise les ordres positifs", "Blaze angle of a reflection grating (degrees, 0 = not set): facets tilted towards local +Y, a positive angle favours positive orders", "Blazewinkel eines Reflexionsgitters (Grad, 0 = nicht angegeben): Facetten zur lokalen +Y-Achse geneigt, ein positiver Winkel begünstigt positive Ordnungen"));
                    }
                    if surf.type_surface == SurfaceType::Ideale {
                        champ(ui, tr!("Focale idéale", "Ideal focal", "Ideale Brennw."), &mut surf.focale_ideale_mm, 0.5, tr!("Focale de la lentille idéale (mm)", "Focal length of the ideal lens (mm)", "Brennweite der idealen Linse (mm)"));
                    }
                    if surf.est_rectangulaire()
                        && ui
                            .checkbox(&mut surf.ouverture_elliptique, tr!("ellipse", "ellipse", "Ellipse"))
                            .on_hover_text(tr!("Ouverture elliptique : ½X et ½Y sont les demi-axes", "Elliptical aperture: ½X and ½Y are the semi-axes", "Elliptische Öffnung: ½X und ½Y sind die Halbachsen"))
                            .changed()
                    {
                        modifie = true;
                    }
                    ui.label(RichText::new(tr!("ordre", "order", "Ordnung")).monospace().color(COL_DOS_CYAN));
                    if ui.add(egui::DragValue::new(&mut surf.reseau_ordre).range(-500..=500)).changed() {
                        modifie = true;
                    }
                    surf.epaisseur_piece_mm = surf.epaisseur_piece_mm.max(0.0);
                    surf.rayon_obstruction = surf.rayon_obstruction.max(0.0);
                    surf.ouverture_rect = [surf.ouverture_rect[0].max(0.0), surf.ouverture_rect[1].max(0.0)];
                });
                // Solves et reprises de la surface sélectionnée
                let surf = &mut self.systeme.surfaces[idx_sel];
                ui.horizontal_wrapped(|ui| {
                    if surf.est_coupure() {
                        if ui
                            .checkbox(&mut surf.inclinaison_avant_decentrement, tr!("inclinaison avant décentrement", "tilt before decenter", "Kippung vor Dezentrierung"))
                            .on_hover_text(tr!("Ordre 1 de Zemax (rotations Z, Y, X puis décentrement) : avec les valeurs opposées, défait une rupture précédente", "Zemax order 1 (rotations Z, Y, X then decenter): with opposite values, undoes a previous break", "Zemax-Reihenfolge 1 (Drehungen Z, Y, X, dann Dezentrierung): mit Gegenwerten wird ein vorheriger Bruch aufgehoben"))
                            .changed()
                        {
                            modifie = true;
                        }
                    }
                    ui.label(RichText::new(tr!("Solves :", "Solves:", "Solves:")).monospace().strong().color(COL_DOS_YELLOW));
                    if !matches!(surf.type_surface, SurfaceType::Ideale | SurfaceType::CoupureRepere) || surf.solve_rayon.is_some() {
                        modifie |= solves::editeur_solve(ui, "solve_rayon", tr!("R", "R", "R"), &mut surf.solve_rayon, ParametreSolve::Rayon, idx_sel + 1);
                    }
                    modifie |= solves::editeur_solve(ui, "solve_ep", tr!("Ép.", "Thk.", "Dicke"), &mut surf.solve_epaisseur, ParametreSolve::Epaisseur, idx_sel + 1);
                    if matches!(surf.type_surface, SurfaceType::Conique | SurfaceType::Aspherique) || surf.solve_conique.is_some() {
                        modifie |= solves::editeur_solve(ui, "solve_k", "k", &mut surf.solve_conique, ParametreSolve::Conique, idx_sel + 1);
                    }
                });
                for a in &self.alertes_solves {
                    ui.label(RichText::new(format!("(!) {a}")).monospace().color(COL_DOS_ORANGE));
                }
                ui.add_space(4.0);
            }

            egui::ScrollArea::both()
                .show(ui, |ui| {
                    egui::Grid::new("grille_lde_dos")
                        .striped(true)
                        .spacing([8.0, 4.0])
                        .show(ui, |ui| {
                            // En-têtes
                            for h in [
                                "Surf#",
                                tr!("Type", "Type", "Typ"),
                                tr!("Commentaire", "Comment", "Kommentar"),
                                tr!("Rayon (mm)", "Radius (mm)", "Radius (mm)"),
                                tr!("Épaisseur", "Thickness", "Dicke"),
                                tr!("Verre", "Glass", "Glas"),
                                tr!("Demi-Diam.", "Semi-Diam.", "Halbdurchm."),
                                tr!("Conique k", "Conic k", "Konik k"),
                            ] {
                                ui.label(
                                    RichText::new(h)
                                        .monospace()
                                        .strong()
                                        .color(COL_DOS_YELLOW),
                                );
                            }
                            ui.end_row();

                            let nb = self.systeme.surfaces.len();
                            let noms_verres: Vec<String> = self
                                .systeme
                                .catalogue
                                .lister()
                                .into_iter()
                                .map(|m| m.nom.clone())
                                .collect();
                            for idx in 0..nb {
                                let est_sel = idx == self.ligne_selectionnee;
                                let tag = if idx + 1 == nb {
                                    format!("#{:02} IMG", idx + 1)
                                } else if self.systeme.surfaces[idx].est_diaphragme {
                                    format!("#{:02} STP", idx + 1)
                                } else {
                                    format!("#{:02}    ", idx + 1)
                                };

                                if ui
                                    .selectable_label(
                                        est_sel,
                                        RichText::new(tag).monospace().strong().color(if est_sel {
                                            COL_DOS_YELLOW
                                        } else {
                                            COL_DOS_CYAN
                                        }),
                                    )
                                    .clicked()
                                {
                                    self.ligne_selectionnee = idx;
                                }

                                let surf = &mut self.systeme.surfaces[idx];

                                // Sélecteur de type de surface
                                egui::ComboBox::from_id_salt(format!("type_surf_{}", idx))
                                    .selected_text(
                                        RichText::new(surf.type_surface.libelle_court())
                                            .monospace(),
                                    )
                                    .width(95.0)
                                    .show_ui(ui, |ui| {
                                        for t in [
                                            SurfaceType::Plane,
                                            SurfaceType::Spherique,
                                            SurfaceType::Conique,
                                            SurfaceType::Aspherique,
                                            SurfaceType::Ideale,
                                            SurfaceType::CoupureRepere,
                                        ] {
                                            if ui
                                                .selectable_value(
                                                    &mut surf.type_surface,
                                                    t,
                                                    t.libelle_court(),
                                                )
                                                .changed()
                                            {
                                                if t == SurfaceType::Ideale {
                                                    surf.rayon = f64::INFINITY;
                                                    if surf.focale_ideale_mm == 0.0 {
                                                        surf.focale_ideale_mm = 100.0;
                                                    }
                                                } else if t == SurfaceType::CoupureRepere {
                                                    surf.rayon = f64::INFINITY;
                                                    surf.solve_rayon = None;
                                                    surf.solve_conique = None;
                                                    if surf.commentaire.is_empty() || surf.commentaire == tr!("Nouvelle Surface", "New Surface", "Neue Fläche") {
                                                        surf.commentaire = tr!("Rupture de repère", "Coordinate break", "Koordinatenbruch").to_string();
                                                    }
                                                } else if t == SurfaceType::Plane {
                                                    surf.rayon = f64::INFINITY;
                                                } else if !surf.rayon.is_finite() {
                                                    surf.rayon = 100.0;
                                                }
                                                modifie = true;
                                            }
                                        }
                                    });

                                // Commentaire
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut surf.commentaire)
                                            .desired_width(155.0)
                                            .font(FontId::new(13.0, FontFamily::Monospace)),
                                    )
                                    .changed()
                                {
                                    modifie = true;
                                }

                                // Rayon (mm)
                                let tirets = || RichText::new("    —    ").monospace().color(COL_DOS_GRAY);
                                if surf.est_coupure() {
                                    ui.label(tirets());
                                } else if let Some(solve) = &surf.solve_rayon {
                                    ui.label(RichText::new(if surf.rayon.is_finite() { format!("{:.4} S", surf.rayon) } else { "INF S".to_string() }).monospace().color(COL_DOS_ORANGE))
                                        .on_hover_text(trf!("Calculé par le solve {}", "Computed by the solve {}", "Berechnet durch Solve {}", solve.libelle()));
                                } else if surf.type_surface == SurfaceType::Plane
                                    || !surf.rayon.is_finite()
                                {
                                    if ui
                                        .button(
                                            RichText::new(tr!("  INFINI  ", "  INFINITY  ", "  UNENDLICH  "))
                                                .monospace()
                                                .color(COL_DOS_GRAY),
                                        )
                                        .on_hover_text(tr!("Cliquer pour passer en rayon fini (100 mm)", "Click to switch to a finite radius (100 mm)", "Klicken für einen endlichen Radius (100 mm)"))
                                        .clicked()
                                    {
                                        surf.type_surface = SurfaceType::Spherique;
                                        surf.rayon = 100.0;
                                        modifie = true;
                                    }
                                } else if ui
                                    .add(
                                        egui::DragValue::new(&mut surf.rayon)
                                            .speed(0.5)
                                            .max_decimals(3),
                                    )
                                    .changed()
                                {
                                    if surf.rayon.abs() < 0.5 {
                                        surf.rayon = if surf.rayon >= 0.0 { 0.5 } else { -0.5 };
                                    }
                                    modifie = true;
                                }

                                // Épaisseur (mm) : négative après un miroir. La plage doit l'inclure,
                                // car egui ramène la valeur affichée dans la plage (ce qui l'écraserait)
                                if let Some(solve) = &surf.solve_epaisseur {
                                    ui.label(RichText::new(format!("{:.4} S", surf.epaisseur)).monospace().color(COL_DOS_ORANGE))
                                        .on_hover_text(trf!("Calculée par le solve {}", "Computed by the solve {}", "Berechnet durch Solve {}", solve.libelle()));
                                } else if ui
                                    .add(
                                        egui::DragValue::new(&mut surf.epaisseur)
                                            .speed(0.25)
                                            .range(-5000.0..=5000.0)
                                            .max_decimals(3),
                                    )
                                    .changed()
                                {
                                    modifie = true;
                                }

                                // Sélecteur de Verre (sans objet pour une rupture de repère)
                                if surf.est_coupure() {
                                    ui.label(tirets());
                                } else {
                                egui::ComboBox::from_id_salt(format!("verre_surf_{}", idx))
                                    .selected_text(RichText::new(&surf.verre).monospace())
                                    .width(80.0)
                                    .show_ui(ui, |ui| {
                                        for v in &noms_verres {
                                            if ui
                                                .selectable_value(
                                                    &mut surf.verre,
                                                    v.clone(),
                                                    v.as_str(),
                                                )
                                                .changed()
                                            {
                                                modifie = true;
                                            }
                                        }
                                    });
                                }

                                // Demi-diamètre (mm)
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut surf.semi_diametre)
                                            .speed(0.2)
                                            .range(0.1..=5000.0)
                                            .max_decimals(2),
                                    )
                                    .changed()
                                {
                                    modifie = true;
                                }

                                // Constante conique k
                                if surf.est_coupure() {
                                    ui.label(tirets());
                                } else if let Some(solve) = &surf.solve_conique {
                                    ui.label(RichText::new(format!("{:.4} S", surf.conique)).monospace().color(COL_DOS_ORANGE))
                                        .on_hover_text(trf!("Calculée par le solve {}", "Computed by the solve {}", "Berechnet durch Solve {}", solve.libelle()));
                                } else if ui
                                    .add(
                                        egui::DragValue::new(&mut surf.conique)
                                            .speed(0.02)
                                            .range(-100.0..=100.0)
                                            .max_decimals(3),
                                    )
                                    .changed()
                                {
                                    // Une sphère ignore la constante conique : on passe en type CONIQUE
                                    if surf.conique.abs() > 1e-9
                                        && surf.type_surface == SurfaceType::Spherique
                                    {
                                        surf.type_surface = SurfaceType::Conique;
                                    }
                                    modifie = true;
                                }

                                ui.end_row();
                            }
                        });
                });
        });

        if modifie {
            self.recalculer();
        }
    }

    fn dessiner_bilan_paraxial(&mut self, ui: &mut egui::Ui) {
        let p = &self.paraxial;
        let s = &self.spot;
        let lsa = &self.lsa;

        cadre_dos(ui, tr!("BILAN OPTIQUE, PARAXIAL & ABERRATIONS", "OPTICAL, PARAXIAL & ABERRATION SUMMARY", "OPTISCHE, PARAXIALE & ABERRATIONSÜBERSICHT"), |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("grille_bilan_paraxial")
                    .spacing([18.0, 2.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new(tr!("Longueur d'onde λ réf :", "Reference wavelength λ:", "Referenzwellenlänge λ :")).monospace());
                        ui.label(
                            RichText::new(format!("{:.2} nm", self.systeme.longueur_onde_ref_nm))
                                .monospace()
                                .strong()
                                .color(COL_DOS_YELLOW),
                        );

                        ui.end_row();

                        ui.label(RichText::new(tr!("Pupille d'Entrée (ENPD):", "Entrance pupil (ENPD) :", "Eintrittspup. (ENPD)  :")).monospace());
                        ui.label(
                            RichText::new(format!("Ø {:.2} mm", p.diametre_pupille_entree_mm))
                                .monospace()
                                .color(COL_DOS_WHITE),
                        );
                        ui.end_row();

                        ui.label(RichText::new(tr!("Focale Effective (EFFL):", "Effective focal (EFFL):", "Eff. Brennweite (EFFL):")).monospace());
                        ui.label(
                            RichText::new(if p.focale_effl_mm.is_finite() {
                                format!("{:.3} mm", p.focale_effl_mm)
                            } else {
                                tr!("INFINIE (Afocal)", "INFINITE (Afocal)", "UNENDLICH (afokal)").to_string()
                            })
                            .monospace()
                            .strong()
                            .color(COL_DOS_CYAN),
                        );

                        ui.end_row();

                        ui.label(RichText::new(tr!("Pupille de Sortie (EXPD):", "Exit pupil (EXPD)     :", "Austrittspup. (EXPD)  :")).monospace());
                        ui.label(
                            RichText::new(format!("Ø {:.2} mm", p.diametre_pupille_sortie_mm))
                                .monospace()
                                .color(COL_DOS_WHITE),
                        );
                        ui.end_row();

                        ui.label(RichText::new(tr!("Tirage Paraxial (BFL)  :", "Paraxial back focus BFL:", "Parax. Schnittw. (BFL):")).monospace());
                        ui.label(
                            RichText::new(if p.tirage_bfl_mm.is_finite() {
                                format!("{:.3} mm", p.tirage_bfl_mm)
                            } else {
                                tr!("INFINI", "INFINITY", "UNENDLICH").to_string()
                            })
                            .monospace()
                            .color(COL_DOS_WHITE),
                        );

                        ui.end_row();

                        ui.label(RichText::new(tr!("Ouverture F/# & NA     :", "Aperture F/# & NA      :", "Öffnung F/# & NA       :")).monospace());
                        ui.label(
                            RichText::new(if p.focale_effl_mm.is_finite() {
                                format!(
                                    "F/{:.2}  (NA = {:.3})",
                                    p.nombre_ouverture_fnum, p.ouverture_numerique_image
                                )
                            } else {
                                "— (afocal)".to_string()
                            })
                            .monospace()
                            .color(COL_DOS_WHITE),
                        );
                        ui.end_row();

                        ui.label(RichText::new(tr!("Rayon Spot RMS (Image) :", "RMS spot radius (image):", "RMS-Spotradius (Bild)  :")).monospace());
                        ui.label(
                            RichText::new(format!("{:.2} µm", s.rayon_rms_um))
                                .monospace()
                                .strong()
                                .color(COL_DOS_GREEN),
                        );

                        ui.end_row();

                        ui.label(RichText::new(tr!("Rayon Disque d'Airy    :", "Airy disk radius       :", "Radius Airy-Scheibchen :")).monospace());
                        ui.label(
                            RichText::new(if s.rayon_airy_um > 0.0 {
                                format!("{:.2} µm", s.rayon_airy_um)
                            } else {
                                "—".to_string()
                            })
                                .monospace()
                                .strong()
                                .color(COL_DOS_YELLOW),
                        );
                        ui.end_row();

                        ui.label(RichText::new(tr!("Aberr. Sphérique (LSA) :", "Spherical aberr. (LSA) :", "Sphär. Aberration (LSA):")).monospace());
                        ui.label(
                            RichText::new(format!("ΔZ = {:.4} mm", lsa.lsa_max_mm))
                                .monospace()
                                .color(COL_DOS_WHITE),
                        );

                        ui.end_row();

                        ui.label(RichText::new(tr!("Longueur Totale Système:", "Total system length    :", "Gesamtlänge des Systems:")).monospace());
                        ui.label(
                            RichText::new(format!("{:.2} mm", p.longueur_totale_mm))
                                .monospace()
                                .color(COL_DOS_WHITE),
                        );
                        ui.end_row();
                        if let Some(d) = self.systeme.objet_fini() {
                            ui.label(RichText::new(tr!("Objet / Grandissement  :", "Object / Magnification :", "Objekt / Abbildungsm.  :")).monospace());
                            ui.label(
                                RichText::new(format!("{:.2} mm / {:+.4}×", d, p.grandissement))
                                    .monospace()
                                    .strong()
                                    .color(COL_DOS_CYAN),
                            );
                            ui.end_row();
                        }
                        if self.systeme.afocal {
                            ui.label(RichText::new(tr!("Grossissement angulaire:", "Angular magnification  :", "Winkelvergrößerung     :")).monospace());
                            ui.label(
                                RichText::new(format!("{:+.4}×", p.grossissement_angulaire))
                                    .monospace()
                                    .strong()
                                    .color(COL_DOS_CYAN),
                            );
                            ui.end_row();
                        }
                    });

                ui.add_space(6.0);
                let diffraction_ok = s.rayon_rms_um <= s.rayon_airy_um && s.rayon_airy_um > 0.0;
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr!("Diagnostic :", "Diagnosis:", "Diagnose:")).monospace());
                    if !p.focale_effl_mm.is_finite() && !self.systeme.afocal {
                        ui.label(
                            RichText::new(tr!("AFOCAL : ajoutez des surfaces ou cochez « afocal »", "AFOCAL: add surfaces or tick \"afocal\"", "AFOKAL: Flächen hinzufügen oder „afokal“ ankreuzen"))
                                .monospace()
                                .strong()
                                .color(COL_DOS_CYAN),
                        );
                    } else if diffraction_ok {
                        ui.label(
                            RichText::new(tr!("[OK] LIMITÉ PAR LA DIFFRACTION", "[OK] DIFFRACTION LIMITED", "[OK] BEUGUNGSBEGRENZT"))
                                .monospace()
                                .strong()
                                .color(COL_DOS_GREEN),
                        );
                    } else {
                        ui.label(
                            RichText::new(tr!("[!] LIMITÉ PAR LES ABERRATIONS", "[!] ABERRATION LIMITED", "[!] ABERRATIONSBEGRENZT"))
                                .monospace()
                                .strong()
                                .color(COL_DOS_YELLOW),
                        );
                    }
                });
            });
        });
    }

    /// Dessine la coupe transversale 2D avec rendu en traits continus (lentilles, cubes séparateurs à 45°, rayons)
    /// Autres configurations à superposer dans les coupes 2D et 3D (copies, solves appliqués)
    fn systemes_superposes(&self) -> Vec<OpticalSystem> {
        if !self.superposer_configs || self.systeme.nb_configurations() <= 1 {
            return Vec::new();
        }
        let mut base = self.systeme.clone();
        base.capturer_configuration();
        (0..base.nb_configurations()).filter(|&k| k != base.configurations.active).map(|k| base.systeme_de_configuration(k)).collect()
    }

    /// Case « Superposer les configurations » (s'il y en a plusieurs)
    fn case_superposition(&mut self, ui: &mut egui::Ui) {
        if self.systeme.nb_configurations() > 1 {
            ui.separator();
            ui.checkbox(&mut self.superposer_configs, tr!("Superposer les configurations", "Overlay configurations", "Konfigurationen überlagern"));
        }
    }

    /// Légende des configurations superposées : une couleur par configuration
    fn legende_configurations(&self, ui: &mut egui::Ui) {
        let sys = &self.systeme;
        if !self.superposer_configs || sys.nb_configurations() <= 1 {
            return;
        }
        let active = sys.configurations.active;
        ui.label(
            RichText::new(trf!("  {} {} (active) : couleurs habituelles", "  {} {} (active): usual colours", "  {} {} (aktiv): übliche Farben", active + 1, sys.configurations.nom(active)))
                .monospace()
                .color(COL_DOS_WHITE),
        );
        for (rang, k) in (0..sys.nb_configurations()).filter(|&k| k != active).enumerate() {
            ui.label(RichText::new(format!("  {} {}", k + 1, sys.configurations.nom(k))).monospace().strong().color(couleur_configuration(rang)));
        }
    }

    fn dessiner_canevas_2d(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr!("Rayons :", "Rays:", "Strahlen:")).monospace());
            ui.add(egui::Slider::new(&mut self.nb_rayons_2d, 3..=25));
            ui.separator();
            if ui.button(tr!("Réinitialiser Vue", "Reset View", "Ansicht zurücksetzen")).clicked() {
                self.zoom = 1.0;
                self.pan_offset = Vec2::ZERO;
            }
            self.case_superposition(ui);
            // Légende limitée à ce que le système affiche réellement
            let sys = &self.systeme;
            let mut legende = vec![tr!("Cyan = Champ sur l'axe", "Cyan = On-axis field", "Cyan = Feld auf der Achse").to_string()];
            if sys.champs_deg.len() > 1 && sys.champs_deg[1].1.abs() > 0.01 {
                let unite = if sys.objet_fini().is_some() { " mm" } else { "°" };
                legende.push(trf!("Vert = Champ {:.1}{}", "Green = Field {:.1}{}", "Grün = Feld {:.1}{}", sys.champs_deg[1].1, unite));
            }
            if sys.surfaces.iter().any(|surf| est_cube_separateur(sys, surf)) {
                legende.push(tr!("Orange = Réfléchis 90° (Cube 50/50)", "Orange = Reflected 90° (50/50 cube)", "Orange = 90° reflektiert (50/50-Cube)").to_string());
                legende.push(tr!("Magenta = Lame 45° / Miroir", "Magenta = 45° plate / Mirror", "Magenta = 45°-Platte / Spiegel").to_string());
            } else if sys
                .surfaces
                .iter()
                .any(|surf| sys.catalogue.resoudre(&surf.verre).est_miroir())
            {
                legende.push(tr!("Magenta = Miroir", "Magenta = Mirror", "Magenta = Spiegel").to_string());
            }
            ui.label(
                RichText::new(format!("  [{}]", legende.join(" | ")))
                    .monospace()
                    .color(COL_DOS_GRAY),
            );
            self.legende_configurations(ui);
        });

        let autres = self.systemes_superposes();

        let dispo = ui.available_size();
        let (response, painter) = ui.allocate_painter(dispo, Sense::click_and_drag());
        let rect = response.rect;
        painter.rect_filled(rect, 0.0, COL_DOS_CANVAS);
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, COL_DOS_CYAN),
            StrokeKind::Inside,
        );

        // Gestion du déplacement (pan) et du zoom molette
        if response.dragged() {
            self.pan_offset += response.drag_delta();
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.1 {
                self.zoom = (self.zoom * (1.0 + scroll * 0.0015)).clamp(0.25, 8.0);
            }
        }

        let sys = &self.systeme;
        let positions_z = sys.positions_z_sommets();
        let reperes = sys.reperes();
        // Cadrage commun à toutes les configurations dessinées
        let zones_sys = zones::zones(sys);
        let (mut cadre, mut max_sd) = zones::cadrage(sys, &zones_sys);
        // Vraies formes des pièces : corps des miroirs, bords des lentilles
        let formes_sys = formes::formes(sys, &zones_sys);
        let coupes: Vec<Vec<formes::Coupe>> = formes_sys.iter().map(|f| f.coupes(sys, &reperes, &zones_sys)).collect();
        for c in &coupes {
            formes::etendre(&mut cadre, c);
        }
        let [mut z_min_sys, mut z_max_sys, mut y_min_sys, mut y_max_sys] = cadre;
        for a in &autres {
            let ([z0, z1, y0, y1], sd_a) = zones::cadrage(a, &zones::zones(a));
            z_min_sys = z_min_sys.min(z0);
            z_max_sys = z_max_sys.max(z1);
            y_min_sys = y_min_sys.min(y0);
            y_max_sys = y_max_sys.max(y1);
            max_sd = max_sd.max(sd_a);
        }

        // Tient compte des surfaces placées en arrière (après un miroir) et du départ des rayons
        let z_min = z_min_sys - 18.0;
        let z_max = z_max_sys.max(z_min_sys + 20.0) + 12.0;
        let largeur_z = (z_max - z_min).max(10.0);
        let hauteur_y = (max_sd * 3.4).max((y_max_sys - y_min_sys) * 1.25).max(10.0);
        let y_milieu = 0.5 * (y_min_sys + y_max_sys);

        let echelle_x = (rect.width() as f64) / largeur_z;
        let echelle_y = (rect.height() as f64) / hauteur_y;
        // Échelle isotrope (respecte les proportions géométriques des cubes et rayons de courbure)
        let echelle = echelle_x.min(echelle_y) * (self.zoom as f64);

        let z_milieu = 0.5 * (z_min + z_max);
        let centre_ecran = rect.center() + self.pan_offset;

        let vers_ecran = |z: f64, y: f64| -> Pos2 {
            Pos2::new(
                centre_ecran.x + ((z - z_milieu) * echelle) as f32,
                centre_ecran.y - ((y - y_milieu) * echelle) as f32,
            )
        };

        // 1. Axe optique (Y = 0), ou ligne brisée qui suit les ruptures de repère
        let couleur_axe = Color32::from_rgb(100, 125, 180);
        if sys.a_des_coupures() {
            let mut axe = vec![vers_ecran(z_min, 0.0)];
            axe.extend(zones::axe(sys, &zones_sys).iter().map(|o| vers_ecran(o.z, o.y)));
            tracer_polyligne(&painter, &axe, 1.08, couleur_axe);
        } else {
            tracer_segment(&painter, vers_ecran(z_min - 50.0, 0.0), vers_ecran(z_max + 50.0, 0.0), 1.08, couleur_axe);
        }

        // 1 bis. Autres configurations, sous l'active : profils des surfaces et faisceaux en traits
        // fins, une couleur par configuration
        let nb_pts_courbe = 48;
        for (rang, a) in autres.iter().enumerate() {
            let couleur = couleur_configuration(rang);
            let pale = couleur.gamma_multiply(0.75);
            let reperes_a = a.reperes();
            let zones_a = zones::zones(a);
            for (idx, surf) in a.surfaces.iter().enumerate() {
                if surf.est_coupure() {
                    continue;
                }
                let zone = zones_a[idx];
                let sd = zone.rayon;
                let pts: Vec<Pos2> = (0..=nb_pts_courbe)
                    .filter_map(|k| {
                        let y = -sd + 2.0 * sd * (k as f64) / (nb_pts_courbe as f64);
                        zone.point(surf, &reperes_a[idx], 0.0, y).map(|g| vers_ecran(g.z, g.y))
                    })
                    .collect();
                tracer_polyligne(&painter, &pts, 1.3, couleur);
            }
            let mut faisceaux = tracer_eventail_meridional(a, 0.0, self.nb_rayons_2d.min(9), a.longueur_onde_ref_nm);
            if a.champs_deg.len() > 1 && a.champs_deg[1].1.abs() > 0.01 {
                faisceaux.extend(tracer_eventail_meridional(a, a.champs_deg[1].1, 5, a.longueur_onde_ref_nm));
            }
            for tr in &faisceaux {
                let mut pts = vec![vers_ecran(tr.rayon_initial.origine.z, tr.rayon_initial.origine.y)];
                pts.extend(tr.impacts.iter().map(|h| vers_ecran(h.point_global.z, h.point_global.y)));
                tracer_polyligne(&painter, &pts, 0.9, pale);
            }
        }

        // 2. Miroirs, réseaux et lentilles à leur vraie forme, puis cubes et surfaces isolées
        let mut etiquettes: Vec<egui::Rect> = Vec::new();
        for (forme, morceaux) in formes_sys.iter().zip(&coupes) {
            let miroir = forme.arriere.is_none();
            let choisie = |i: usize| i == self.ligne_selectionnee;
            let (fond, bord) = if miroir { (COL_MIROIR_FILL, COL_MIROIR_BORD) } else { (COL_VERRE_FILL, COL_DOS_WHITE) };
            for c in morceaux {
                let avant: Vec<Pos2> = c.avant.iter().map(|p| vers_ecran(p.0, p.1)).collect();
                let arriere: Vec<Pos2> = c.arriere.iter().map(|p| vers_ecran(p.0, p.1)).collect();
                // Maillage de bandes : convient aussi aux ménisques et aux lentilles divergentes
                let mut maillage = egui::Mesh::default();
                for (a, b) in avant.iter().zip(&arriere) {
                    maillage.colored_vertex(*a, fond);
                    maillage.colored_vertex(*b, fond);
                }
                for k in 1..avant.len() as u32 {
                    maillage.add_triangle(2 * k - 2, 2 * k - 1, 2 * k);
                    maillage.add_triangle(2 * k - 1, 2 * k + 1, 2 * k);
                }
                painter.add(Shape::mesh(maillage));
                for (a, b) in [(avant.first(), arriere.first()), (avant.last(), arriere.last())] {
                    if let (Some(&a), Some(&b)) = (a, b) {
                        tracer_segment(&painter, a, b, 1.2, bord);
                    }
                }
                let (e, col) = match forme.arriere {
                    Some(j) if choisie(j) => (1.8, COL_DOS_YELLOW),
                    _ => (1.2, bord),
                };
                tracer_polyligne(&painter, &arriere, e, col);
                let (e, col) = if choisie(forme.avant) {
                    (1.8, COL_DOS_YELLOW)
                } else if miroir {
                    (1.8, COL_DOS_MAGENTA)
                } else {
                    (1.2, bord)
                };
                tracer_polyligne(&painter, &avant, e, col);
                // Nom du verre au-dessus de la lentille, sauf s'il recouvre un autre nom
                if !miroir {
                    let pts = avant.iter().chain(&arriere);
                    let boite = pts.fold(egui::Rect::NOTHING, |r, p| r.union(egui::Rect::from_min_max(*p, *p)));
                    let texte = painter.layout_no_wrap(sys.surfaces[forme.avant].verre.clone(), FontId::new(11.5, FontFamily::Monospace), COL_DOS_CYAN);
                    let place = Align2::CENTER_BOTTOM.anchor_size(boite.center_top() - Vec2::new(0.0, 5.0), texte.size());
                    if !etiquettes.iter().any(|r| r.intersects(place)) {
                        painter.galley(place.min, texte, COL_DOS_CYAN);
                        etiquettes.push(place);
                    }
                }
            }
        }
        let dans_forme = |i: usize| formes_sys.iter().any(|f| f.avant == i || f.arriere == Some(i));
        for (idx, (surf, &z_sommet)) in sys.surfaces.iter().zip(positions_z.iter()).enumerate() {
            if surf.est_coupure() || (dans_forme(idx) && !est_cube_separateur(sys, surf)) {
                continue;
            }
            let rep = &reperes[idx];
            let zone = zones_sys[idx];
            let sd = zone.rayon;
            let mat = sys.catalogue.resoudre(&surf.verre);

            // Points du profil de la surface courante (de -sd à +sd)
            let mut pts_surf = Vec::with_capacity(nb_pts_courbe + 1);
            for k in 0..=nb_pts_courbe {
                let y = -sd + 2.0 * sd * (k as f64) / (nb_pts_courbe as f64);
                if let Some(g) = zone.point(surf, rep, 0.0, y) {
                    pts_surf.push(vers_ecran(g.z, g.y));
                }
            }

            // Si cette surface est suivie d'un milieu en verre, on dessine le corps de la lentille ou du cube
            if let Some(suiv) = zones::surface_suivante(sys, idx).filter(|_| est_verre(sys, surf)) {
                let surf_suiv = &sys.surfaces[suiv];
                let z_suiv = positions_z[suiv];
                let zone_suiv = zones_sys[suiv];
                let sd_suiv = zone_suiv.rayon;

                let mut pts_suiv = Vec::with_capacity(nb_pts_courbe + 1);
                for k in (0..=nb_pts_courbe).rev() {
                    let y = -sd_suiv + 2.0 * sd_suiv * (k as f64) / (nb_pts_courbe as f64);
                    if let Some(g) = zone_suiv.point(surf_suiv, &reperes[suiv], 0.0, y) {
                        pts_suiv.push(vers_ecran(g.z, g.y));
                    }
                }

                let comm_up = surf.commentaire.to_uppercase();
                let est_cube = comm_up.contains("CUBE")
                    || comm_up.contains("SEPARAT")
                    || comm_up.contains("SÉPARAT");

                // Remplissage par un maillage de bandes horizontales : convient aussi aux ménisques
                // et aux lentilles divergentes, sans joint visible entre les bandes
                let couleur_fond = if est_cube {
                    COL_CUBE_FILL
                } else {
                    COL_VERRE_FILL
                };
                let sd_bande = sd.min(sd_suiv);
                let nb_bandes = 48;
                let bord = |z: &zones::Zone, s: &Surface, r: &Repere, y: f64| {
                    z.point(s, r, 0.0, y).map(|g| vers_ecran(g.z, g.y))
                };
                let mut maillage = egui::Mesh::default();
                for k in 0..nb_bandes {
                    let ya = -sd_bande + 2.0 * sd_bande * (k as f64) / (nb_bandes as f64);
                    let yb = -sd_bande + 2.0 * sd_bande * ((k + 1) as f64) / (nb_bandes as f64);
                    if let (Some(a1), Some(b1), Some(b2), Some(a2)) = (
                        bord(&zone, surf, rep, ya),
                        bord(&zone, surf, rep, yb),
                        bord(&zone_suiv, surf_suiv, &reperes[suiv], yb),
                        bord(&zone_suiv, surf_suiv, &reperes[suiv], ya),
                    ) {
                        let i0 = maillage.vertices.len() as u32;
                        for p in [a1, b1, b2, a2] {
                            maillage.colored_vertex(p, couleur_fond);
                        }
                        maillage.add_triangle(i0, i0 + 1, i0 + 2);
                        maillage.add_triangle(i0, i0 + 2, i0 + 3);
                    }
                }
                painter.add(Shape::mesh(maillage));

                // Bords haut et bas
                if let (Some(&haut_g), Some(&bas_g), Some(&haut_d), Some(&bas_d)) = (
                    pts_surf.last(),
                    pts_surf.first(),
                    pts_suiv.first(),
                    pts_suiv.last(),
                ) {
                    tracer_segment(&painter, haut_g, haut_d, 1.44, COL_DOS_WHITE);
                    tracer_segment(&painter, bas_g, bas_d, 1.44, COL_DOS_WHITE);

                    // Si c'est un Cube Séparateur, on trace clairement la lame diagonale semi-réfléchissante à 45° !
                    if est_cube {
                        // Lame de (y = -sd, z min) à (y = +sd, z max), comme pour le calcul des reflets
                        let (lame_bas, lame_haut) = if z_suiv >= z_sommet {
                            (bas_g, haut_d)
                        } else {
                            (bas_d, haut_g)
                        };
                        tracer_segment(&painter, lame_bas, lame_haut, 1.56, COL_DOS_MAGENTA);
                        let centre_cube = Pos2::new(
                            0.5 * (bas_g.x + haut_d.x),
                            bas_g.y + 14.0,
                        );
                        painter.text(
                            centre_cube,
                            Align2::CENTER_TOP,
                            tr!("CUBE SÉPARATEUR 50/50", "50/50 BEAM SPLITTER CUBE", "50/50-STRAHLTEILER-CUBE"),
                            FontId::new(11.5, FontFamily::Monospace),
                            COL_DOS_YELLOW,
                        );

                        // Plan miroir/détecteur latéral en haut du bras réfléchi à 90°
                        let y_bras = sd * 2.65;
                        let m_g = vers_ecran(z_sommet + 0.1 * (z_suiv - z_sommet), y_bras);
                        let m_d = vers_ecran(z_suiv - 0.1 * (z_suiv - z_sommet), y_bras);
                        tracer_segment(&painter, m_g, m_d, 1.56, COL_DOS_MAGENTA);
                        painter.text(
                            Pos2::new(0.5 * (m_g.x + m_d.x), m_g.y - 5.0),
                            Align2::CENTER_BOTTOM,
                            tr!("FAISCEAU RÉFLÉCHI 90° (50%)", "BEAM REFLECTED 90° (50%)", "UM 90° REFLEKTIERTES BÜNDEL (50%)"),
                            FontId::new(11.0, FontFamily::Monospace),
                            COL_DOS_ORANGE,
                        );
                    } else {
                        let centre_lentille = Pos2::new(
                            0.5 * (haut_g.x + haut_d.x),
                            haut_g.y.min(haut_d.y) - 6.0,
                        );
                        painter.text(
                            centre_lentille,
                            Align2::CENTER_BOTTOM,
                            &surf.verre,
                            FontId::new(11.5, FontFamily::Monospace),
                            COL_DOS_CYAN,
                        );
                    }
                }
            }

            // Tracé du dioptre lui-même
            let couleur_dioptre = if idx == self.ligne_selectionnee {
                COL_DOS_YELLOW
            } else if mat.est_miroir() {
                COL_DOS_MAGENTA
            } else {
                COL_DOS_WHITE
            };
            let epaisseur = if idx == self.ligne_selectionnee {
                1.8
            } else {
                1.45
            };
            tracer_polyligne(&painter, &pts_surf, epaisseur, couleur_dioptre);
        }

        // 3. Tracé des éventails de rayons lumineux (Champ hors-axe + Champ sur l'axe)
        if sys.champs_deg.len() > 1 && sys.champs_deg[1].1.abs() > 0.01 {
            let rayons_champ = tracer_eventail_meridional(
                sys,
                sys.champs_deg[1].1,
                7,
                sys.longueur_onde_ref_nm,
            );
            for tr in &rayons_champ {
                let mut pts = Vec::with_capacity(tr.impacts.len() + 1);
                pts.push(vers_ecran(
                    tr.rayon_initial.origine.z,
                    tr.rayon_initial.origine.y,
                ));
                for hit in &tr.impacts {
                    pts.push(vers_ecran(hit.point_global.z, hit.point_global.y));
                }
                tracer_polyligne(&painter, &pts, 1.2, COL_DOS_GREEN);
            }
        }

        let rayons_axe = tracer_eventail_meridional(
            sys,
            0.0,
            self.nb_rayons_2d,
            sys.longueur_onde_ref_nm,
        );
        for tr in &rayons_axe {
            let mut pts = Vec::with_capacity(tr.impacts.len() + 1);
            pts.push(vers_ecran(
                tr.rayon_initial.origine.z,
                tr.rayon_initial.origine.y,
            ));
            for hit in &tr.impacts {
                pts.push(vers_ecran(hit.point_global.z, hit.point_global.y));
            }
            tracer_polyligne(&painter, &pts, 1.32, COL_DOS_CYAN);
        }

        // 4. Tracé des rayons réfléchis à 90° par la lame séparatrice à 45° de chaque Cube Séparateur
        let polylignes_refl = calculer_rayons_reflechis_cubes(sys, &positions_z, &rayons_axe);
        for poly in &polylignes_refl {
            let pts_ecran: Vec<Pos2> = poly.iter().map(|p| vers_ecran(p.z, p.y)).collect();
            if let Some(&p_split_ecran) = pts_ecran.first() {
                painter.circle_filled(p_split_ecran, 2.5, COL_DOS_YELLOW);
            }
            if let Some(&p_ext_ecran) = pts_ecran.last() {
                painter.circle_filled(p_ext_ecran, 2.2, COL_DOS_ORANGE);
            }
            tracer_polyligne(&painter, &pts_ecran, 1.38, COL_DOS_ORANGE);
        }
    }

    /// Dessine la projection 3D isométrique filaire en traits continus (orientable à la souris)
    fn dessiner_canevas_3d(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr!("Lacet (Yaw) :", "Yaw:", "Gieren:")).monospace());
            ui.add(egui::Slider::new(&mut self.yaw_3d_deg, -180.0..=180.0).suffix("°"));
            ui.label(RichText::new(tr!("Tangage (Pitch) :", "Pitch:", "Nicken:")).monospace());
            ui.add(egui::Slider::new(&mut self.pitch_3d_deg, -85.0..=85.0).suffix("°"));
            if ui.button(tr!("Réinitialiser Angle 3D", "Reset 3D Angle", "3D-Winkel zurücksetzen")).clicked() {
                self.yaw_3d_deg = 32.0;
                self.pitch_3d_deg = 20.0;
                self.zoom = 1.0;
            }
            self.case_superposition(ui);
            self.legende_configurations(ui);
            if self.systeme.surfaces.iter().any(|surf| est_cube_separateur(&self.systeme, surf)) {
                ui.label(
                    RichText::new(tr!("  (Cyan = Transmis | Orange = Réfléchis 90° Cube 50/50)", "  (Cyan = Transmitted | Orange = Reflected 90° 50/50 cube)", "  (Cyan = Durchgelassen | Orange = 90° reflektiert 50/50-Cube)"))
                        .monospace()
                        .color(COL_DOS_YELLOW),
                );
            }
        });

        let dispo = ui.available_size();
        let (response, painter) = ui.allocate_painter(dispo, Sense::click_and_drag());
        let rect = response.rect;
        painter.rect_filled(rect, 0.0, COL_DOS_CANVAS);
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, COL_DOS_GREEN),
            StrokeKind::Inside,
        );

        if response.dragged() {
            let delta = response.drag_delta();
            self.yaw_3d_deg += (delta.x as f64) * 0.45;
            self.pitch_3d_deg = (self.pitch_3d_deg + (delta.y as f64) * 0.45).clamp(-85.0, 85.0);
        }
        if response.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.1 {
                self.zoom = (self.zoom * (1.0 + scroll * 0.0015)).clamp(0.25, 8.0);
            }
        }

        let sys = &self.systeme;
        let positions_z = sys.positions_z_sommets();
        let reperes = sys.reperes();
        let autres = self.systemes_superposes();
        let zones_sys = zones::zones(sys);
        let (mut cadre, mut max_sd) = zones::cadrage(sys, &zones_sys);
        let formes_sys = formes::formes(sys, &zones_sys);
        for f in &formes_sys {
            formes::etendre(&mut cadre, &f.coupes(sys, &reperes, &zones_sys));
        }
        let [mut z_min_sys, mut z_max_sys, mut y_min_sys, mut y_max_sys] = cadre;
        // Cadrage commun à toutes les configurations dessinées
        for a in &autres {
            let ([z0, z1, y0, y1], sd_a) = zones::cadrage(a, &zones::zones(a));
            z_min_sys = z_min_sys.min(z0);
            z_max_sys = z_max_sys.max(z1);
            y_min_sys = y_min_sys.min(y0);
            y_max_sys = y_max_sys.max(y1);
            max_sd = max_sd.max(sd_a);
        }
        let longueur = (z_max_sys - z_min_sys).max(y_max_sys - y_min_sys).max(20.0);
        let z_centre = 0.5 * (z_min_sys + z_max_sys);
        let y_centre = 0.5 * (y_min_sys + y_max_sys);

        let echelle = ((rect.width().min(rect.height()) as f64)
            / (longueur * 1.15).max(max_sd * 3.2))
            * (self.zoom as f64);
        let centre = rect.center();
        let yaw = self.yaw_3d_deg.to_radians();
        let pitch = self.pitch_3d_deg.to_radians();

        let projeter = |p: Point3| -> Pos2 {
            let x = p.x;
            let y = p.y - y_centre;
            let z = p.z - z_centre;
            let x1 = z * yaw.cos() + x * yaw.sin();
            let z1 = -z * yaw.sin() + x * yaw.cos();
            let u = x1;
            let v = y * pitch.cos() - z1 * pitch.sin();
            Pos2::new(
                centre.x + (u * echelle) as f32,
                centre.y - (v * echelle) as f32,
            )
        };

        // 0. Autres configurations, sous l'active : contour et méridiens des surfaces, faisceau
        // sur l'axe, en traits fins d'une couleur par configuration
        for (rang, a) in autres.iter().enumerate() {
            let couleur = couleur_configuration(rang);
            let pale = couleur.gamma_multiply(0.7);
            for tr in &tracer_grille_hexapolaire(a, 0.0, 0.0, 1, a.longueur_onde_ref_nm) {
                let mut pts = vec![projeter(tr.rayon_initial.origine)];
                pts.extend(tr.impacts.iter().map(|h| projeter(h.point_global)));
                tracer_polyligne(&painter, &pts, 0.9, pale);
            }
            let reperes_a = a.reperes();
            let zones_a = zones::zones(a);
            for (idx, surf) in a.surfaces.iter().enumerate() {
                if surf.est_coupure() {
                    continue;
                }
                let rep = reperes_a[idx];
                let zone = zones_a[idx];
                let sd = zone.rayon;
                let pts: Vec<Pos2> = (0..=40)
                    .filter_map(|k| {
                        let th = std::f64::consts::TAU * (k as f64) / 40.0;
                        zone.point(surf, &rep, sd * th.cos(), sd * th.sin()).map(&projeter)
                    })
                    .collect();
                tracer_polyligne(&painter, &pts, 1.2, couleur);
                for &(ca, sa) in &[(1.0, 0.0), (0.0, 1.0)] {
                    let pts: Vec<Pos2> = (0..=24)
                        .filter_map(|k| {
                            let r_s = -sd + 2.0 * sd * (k as f64) / 24.0;
                            zone.point(surf, &rep, r_s * ca, r_s * sa).map(&projeter)
                        })
                        .collect();
                    tracer_polyligne(&painter, &pts, 1.0, couleur);
                }
            }
        }

        // 1. Faisceau 3D hexapolaire (rayons transmis + rayons réfléchis à 90° dans les cubes séparateurs)
        let faisceau = tracer_grille_hexapolaire(sys, 0.0, 0.0, 2, sys.longueur_onde_ref_nm);
        for tr in &faisceau {
            let mut pts = Vec::with_capacity(tr.impacts.len() + 1);
            pts.push(projeter(tr.rayon_initial.origine));
            for hit in &tr.impacts {
                pts.push(projeter(hit.point_global));
            }
            tracer_polyligne(&painter, &pts, 1.2, COL_DOS_CYAN);
        }

        let polylignes_refl_3d = calculer_rayons_reflechis_cubes(sys, &positions_z, &faisceau);
        for poly in &polylignes_refl_3d {
            let pts_3d: Vec<Pos2> = poly.iter().map(|&p| projeter(p)).collect();
            if let Some(&p_split) = pts_3d.first() {
                painter.circle_filled(p_split, 2.2, COL_DOS_YELLOW);
            }
            tracer_polyligne(&painter, &pts_3d, 1.32, COL_DOS_ORANGE);
        }

        // 2. Pièces à leur vraie forme : silhouette teintée, bords des deux faces, trou, méridiens
        for f in &formes_sys {
            let miroir = f.arriere.is_none();
            let [avant, arriere] = f.bords(sys, &reperes, &zones_sys).map(|b| b.into_iter().map(&projeter).collect::<Vec<Pos2>>());
            let couleur = |i: usize, sinon: Color32| if i == self.ligne_selectionnee { COL_DOS_YELLOW } else { sinon };
            let face = couleur(f.avant, if miroir { COL_DOS_MAGENTA } else { COL_DOS_GREEN });
            let dos = f.arriere.map_or(COL_MIROIR_BORD, |j| couleur(j, COL_DOS_GREEN));
            let silhouette = formes::enveloppe(avant.iter().chain(&arriere).map(|p| (p.x as f64, p.y as f64)).collect());
            let fond = if miroir { COL_MIROIR_FILL } else { COL_VERRE_FILL }.gamma_multiply(0.5);
            painter.add(Shape::convex_polygon(silhouette.iter().map(|p| Pos2::new(p.0 as f32, p.1 as f32)).collect(), fond, Stroke::NONE));
            let bord = if miroir { COL_MIROIR_BORD } else { COL_DOS_WHITE };
            let pas = (avant.len() / 8).max(1);
            for (a, b) in avant.iter().zip(&arriere).step_by(pas) {
                tracer_segment(&painter, *a, *b, 1.0, bord);
            }
            tracer_polyligne(&painter, &arriere, 1.1, dos);
            if let Some([a, b]) = f.bords_trou(sys, &reperes, &zones_sys) {
                tracer_polyligne(&painter, &b.into_iter().map(&projeter).collect::<Vec<_>>(), 1.0, dos);
                tracer_polyligne(&painter, &a.into_iter().map(&projeter).collect::<Vec<_>>(), 1.2, face);
            }
            for m in f.meridiens(sys, &reperes, &zones_sys) {
                tracer_polyligne(&painter, &m.into_iter().map(&projeter).collect::<Vec<_>>(), 1.0, face);
            }
            tracer_polyligne(&painter, &avant, 1.4, face);
        }
        let dans_forme = |i: usize| formes_sys.iter().any(|f| f.avant == i || f.arriere == Some(i));

        // Cubes séparateurs, lentilles idéales, surfaces isolées et plan image
        let nb_cercle = 40;
        let nb_meridien = 24;
        for (idx, (surf, &z_sommet)) in sys.surfaces.iter().zip(positions_z.iter()).enumerate() {
            if surf.est_coupure() || (dans_forme(idx) && !est_cube_separateur(sys, surf)) {
                continue;
            }
            let rep = reperes[idx];
            let zone = zones_sys[idx];
            // Point de la surface, à (x, y) du centre de la pièce, projeté à l'écran
            let local = |x: f64, y: f64| zone.point(surf, &rep, x, y).map(&projeter);
            let sd = zone.rayon;
            let mat = sys.catalogue.resoudre(&surf.verre);
            let couleur = if idx == self.ligne_selectionnee {
                COL_DOS_YELLOW
            } else if mat.est_miroir() {
                COL_DOS_MAGENTA
            } else {
                COL_DOS_GREEN
            };

            let comm_up = surf.commentaire.to_uppercase();
            let est_cube = comm_up.contains("CUBE")
                || comm_up.contains("SEPARAT")
                || comm_up.contains("SÉPARAT");

            if est_cube {
                // Face carrée 3D
                let coins = [
                    projeter(Point3::new(-sd, -sd, z_sommet)),
                    projeter(Point3::new(sd, -sd, z_sommet)),
                    projeter(Point3::new(sd, sd, z_sommet)),
                    projeter(Point3::new(-sd, sd, z_sommet)),
                    projeter(Point3::new(-sd, -sd, z_sommet)),
                ];
                tracer_polyligne(&painter, &coins, 1.44, couleur);
            } else {
                // Anneaux concentriques 3D
                for &f_r in &[1.0, 0.55] {
                    let r = sd * f_r;
                    let pts: Vec<Pos2> = (0..=nb_cercle)
                        .filter_map(|k| {
                            let th = std::f64::consts::TAU * (k as f64) / (nb_cercle as f64);
                            local(r * th.cos(), r * th.sin())
                        })
                        .collect();
                    tracer_polyligne(&painter, &pts, 1.32, couleur);
                }
                // Méridiens XZ et YZ
                for &(ca, sa) in &[(1.0, 0.0), (0.0, 1.0)] {
                    let mut pts = Vec::with_capacity(nb_meridien + 1);
                    for k in 0..=nb_meridien {
                        let r_s = -sd + 2.0 * sd * (k as f64) / (nb_meridien as f64);
                        pts.extend(local(r_s * ca, r_s * sa));
                    }
                    tracer_polyligne(&painter, &pts, 1.2, couleur);
                }
            }

            // Liaison longitudinale entre l'entrée et la sortie d'un composant en verre
            if let Some(suiv) = zones::surface_suivante(sys, idx).filter(|_| est_verre(sys, surf)) {
                let surf_suiv = &sys.surfaces[suiv];
                let z_suiv = positions_z[suiv];
                let zone_suiv = zones_sys[suiv];
                let sd_suiv = zone_suiv.rayon;
                if est_cube {
                    for &(sx, sy) in &[(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                        tracer_segment(&painter, projeter(Point3::new(sx * sd, sy * sd, z_sommet)), projeter(Point3::new(sx * sd_suiv, sy * sd_suiv, z_suiv)), 1.38, COL_DOS_WHITE);
                    }
                    // Plan diagonal séparateur 3D à 45° en magenta
                    let d1 = projeter(Point3::new(-sd, -sd, z_sommet));
                    let d2 = projeter(Point3::new(sd, -sd, z_sommet));
                    let d3 = projeter(Point3::new(sd_suiv, sd_suiv, z_suiv));
                    let d4 = projeter(Point3::new(-sd_suiv, sd_suiv, z_suiv));
                    tracer_polyligne(&painter, &[d1, d2, d3, d4, d1], 1.44, COL_DOS_MAGENTA);
                    // Plan détecteur / miroir latéral 3D sur le bras réfléchi à 90° (y = +2.65 * sd)
                    let y_bras = sd * 2.65;
                    let z_m1 = z_sommet + 0.1 * (z_suiv - z_sommet);
                    let z_m2 = z_suiv - 0.1 * (z_suiv - z_sommet);
                    let x_m = sd * 0.8;
                    let m1 = projeter(Point3::new(-x_m, y_bras, z_m1));
                    let m2 = projeter(Point3::new(x_m, y_bras, z_m1));
                    let m3 = projeter(Point3::new(x_m, y_bras, z_m2));
                    let m4 = projeter(Point3::new(-x_m, y_bras, z_m2));
                    tracer_polyligne(&painter, &[m1, m2, m3, m4, m1], 1.32, COL_DOS_ORANGE);
                } else {
                    let rep_suiv = reperes[suiv];
                    for k in 0..8 {
                        let th = 2.0 * std::f64::consts::PI * (k as f64) / 8.0;
                        if let (Some(p1), Some(p2)) = (
                            local(sd * th.cos(), sd * th.sin()),
                            zone_suiv.point(surf_suiv, &rep_suiv, sd_suiv * th.cos(), sd_suiv * th.sin()).map(&projeter),
                        ) {
                            tracer_segment(&painter, p1, p2, 1.2, COL_DOS_WHITE);
                        }
                    }
                }
            }
        }
    }

    /// Dessine le Spot Diagram polychromatique et le disque d'Airy en traits continus terminal
    fn dessiner_canevas_spot(&mut self, ui: &mut egui::Ui) {
        let spot = &self.spot;
        let u = if self.systeme.afocal { "µrad" } else { "µm" };
        ui.checkbox(
            &mut self.spot_par_lambda,
            tr!(
                "Chaque longueur d'onde autour de son centroïde (spectrographes)",
                "Each wavelength about its own centroid (spectrographs)",
                "Jede Wellenlänge um ihren eigenen Schwerpunkt (Spektrographen)"
            ),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(trf!(
                    "Rayons transmis : {}  |  Rayon RMS = {:.2} {u}  |  Rayon GEO = {:.2} {u}  |  Disque d'Airy (jaune) = {:.2} {u}", "Rays transmitted: {}  |  RMS radius = {:.2} {u}  |  GEO radius = {:.2} {u}  |  Airy disk (yellow) = {:.2} {u}", "Durchgelassene Strahlen: {}  |  RMS-Radius = {:.2} {u}  |  GEO-Radius = {:.2} {u}  |  Airy-Scheibchen (gelb) = {:.2} {u}",
                    spot.nb_rayons_valides, spot.rayon_rms_um, spot.rayon_geo_um, spot.rayon_airy_um
                ))
                .monospace()
                .strong()
                .color(COL_DOS_YELLOW),
            );
        });

        let dispo = ui.available_size();
        let (_resp, painter) = ui.allocate_painter(dispo, Sense::hover());
        let rect = _resp.rect;
        painter.rect_filled(rect, 0.0, COL_DOS_CANVAS);

        let cote = rect.width().min(rect.height()) * 0.88;
        let centre = rect.center();
        let airy_mm = spot.rayon_airy_um * 1e-3;
        // Centroïde de chaque longueur d'onde (option spectrographe) ou centroïde commun
        let mut centroides: std::collections::HashMap<u64, (f64, f64, f64)> = std::collections::HashMap::new();
        for pt in &spot.points {
            let e = centroides.entry(pt.longueur_onde_nm.to_bits()).or_insert((0.0, 0.0, 0.0));
            *e = (e.0 + pt.x_mm, e.1 + pt.y_mm, e.2 + 1.0);
        }
        let centre_de = |l: f64| -> (f64, f64) {
            if self.spot_par_lambda {
                centroides.get(&l.to_bits()).map(|c| (c.0 / c.2, c.1 / c.2)).unwrap_or(spot.centroide_mm)
            } else {
                spot.centroide_mm
            }
        };
        let geo_mm = if self.spot_par_lambda {
            spot.points
                .iter()
                .map(|p| {
                    let c = centre_de(p.longueur_onde_nm);
                    (p.x_mm - c.0).hypot(p.y_mm - c.1)
                })
                .fold(0.0, f64::max)
        } else {
            spot.etendue_um * 1e-3
        };
        let demi_echelle = (geo_mm.max(airy_mm) * 1.35).max(0.002);
        let echelle = (cote as f64 * 0.5) / demi_echelle;

        // Grille et axes centrés sur le centroïde
        tracer_segment(&painter, Pos2::new(centre.x - cote * 0.5, centre.y), Pos2::new(centre.x + cote * 0.5, centre.y), 1.08, Color32::from_rgb(80, 100, 150));
        tracer_segment(&painter, Pos2::new(centre.x, centre.y - cote * 0.5), Pos2::new(centre.x, centre.y + cote * 0.5), 1.08, Color32::from_rgb(80, 100, 150));

        // Cercle de diffraction d'Airy en traits continus
        if airy_mm > 0.0 {
            let r_px = (airy_mm * echelle) as f32;
            let nb_c = 64;
            let mut pts_airy = Vec::with_capacity(nb_c + 1);
            for k in 0..=nb_c {
                let th = 2.0 * std::f32::consts::PI * (k as f32) / (nb_c as f32);
                pts_airy.push(Pos2::new(
                    centre.x + r_px * th.cos(),
                    centre.y + r_px * th.sin(),
                ));
            }
            tracer_polyligne(&painter, &pts_airy, 1.44, COL_DOS_YELLOW);
        }

        // Impacts des rayons (carrés lumineux style terminal)
        for pt in &spot.points {
            let (cx, cy) = centre_de(pt.longueur_onde_nm);
            let px = centre.x + ((pt.x_mm - cx) * echelle) as f32;
            let py = centre.y - ((pt.y_mm - cy) * echelle) as f32;
            let (r, g, b) = crate::core::spectre::couleur_spectrale(pt.longueur_onde_nm);
            let col = Color32::from_rgb(
                (55.0 + 200.0 * r) as u8,
                (55.0 + 200.0 * g) as u8,
                (55.0 + 200.0 * b) as u8,
            );
            painter.circle_filled(Pos2::new(px, py), 2.0, col);
        }
    }

    /// Dessine la courbe d'Aberration Sphérique Longitudinale (LSA) en traits continus
    fn dessiner_canevas_lsa(&mut self, ui: &mut egui::Ui) {
        use aberrations::{Courbe, echelle, graphe};
        let lsa = &self.lsa;
        // Une courbe par longueur d'onde, dans l'ordre des hauteurs pupillaires
        let mut longueurs: Vec<f64> = Vec::new();
        for e in &lsa.echantillons {
            if !longueurs.iter().any(|l| (l - e.longueur_onde_nm).abs() < 1e-9) {
                longueurs.push(e.longueur_onde_nm);
            }
        }
        let courbes: Vec<Courbe> = longueurs
            .iter()
            .map(|&l| {
                let mut points: Vec<(f64, f64)> = lsa
                    .echantillons
                    .iter()
                    .filter(|e| (e.longueur_onde_nm - l).abs() < 1e-9)
                    .map(|e| (e.delta_z_mm, e.pupille_py))
                    .collect();
                points.sort_by(|a, b| a.1.total_cmp(&b.1));
                Courbe { points, couleur: couleur_spectre(l), tirets: false }
            })
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(trf!(
                    "LSA crête-à-crête à {:.1} nm = {:.4} mm — intersection des rayons avec l'axe, depuis le plan image :",
                    "Peak-to-valley LSA at {:.1} nm = {:.4} mm — ray intersections with the axis, from the image plane:",
                    "LSA Spitze-Tal bei {:.1} nm = {:.4} mm — Achsenschnittpunkte der Strahlen, ab der Bildebene:",
                    self.systeme.longueur_onde_ref_nm,
                    lsa.lsa_max_mm
                ))
                .monospace()
                .strong()
                .color(COL_DOS_YELLOW),
            );
            for &l in &longueurs {
                ui.label(RichText::new(format!("— {l:.1} nm")).monospace().strong().color(couleur_spectre(l)));
            }
        });
        let e = echelle(lsa.echantillons.iter().map(|s| s.delta_z_mm), 1e-4);
        graphe(
            ui,
            ui.available_size(),
            tr!("Hauteur pupillaire py", "Pupil height py", "Pupillenhöhe py"),
            tr!("ΔZ (mm)", "ΔZ (mm)", "ΔZ (mm)"),
            (-e, e),
            (0.0, 1.0),
            &courbes,
        );
    }

    fn dessiner_table_verres(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::both().show(ui, |ui| {
            egui::Grid::new("grille_catalogue_verres_gui")
                .striped(true)
                .spacing([24.0, 6.0])
                .show(ui, |ui| {
                    for h in [
                        tr!("Matériau", "Material", "Material"),
                        tr!("Indice nd (587.6 nm)", "Index nd (587.6 nm)", "Index nd (587.6 nm)"),
                        tr!("Nombre d'Abbe Vd", "Abbe number Vd", "Abbe-Zahl Vd"),
                        tr!("Indice nF (486.1 nm)", "Index nF (486.1 nm)", "Index nF (486.1 nm)"),
                        tr!("Indice nC (656.3 nm)", "Index nC (656.3 nm)", "Index nC (656.3 nm)"),
                        tr!("Dispersion", "Dispersion", "Dispersion"),
                    ] {
                        ui.label(
                            RichText::new(h)
                                .monospace()
                                .strong()
                                .color(COL_DOS_YELLOW),
                        );
                    }
                    ui.end_row();

                    for mat in self.systeme.catalogue.lister() {
                        ui.label(
                            RichText::new(&mat.nom)
                                .monospace()
                                .strong()
                                .color(COL_DOS_CYAN),
                        );
                        ui.label(
                            RichText::new(format!("{:.5}", mat.indice_refraction(587.5618)))
                                .monospace(),
                        );
                        let vd_txt = match &mat.kind {
                            crate::core::glass::MediumKind::Verre { vd, .. } => format!("{:.2}", vd),
                            _ => "-".to_string(),
                        };
                        ui.label(RichText::new(vd_txt).monospace().color(COL_DOS_YELLOW));
                        ui.label(
                            RichText::new(format!("{:.5}", mat.indice_refraction(486.1327)))
                                .monospace(),
                        );
                        ui.label(
                            RichText::new(format!("{:.5}", mat.indice_refraction(656.2725)))
                                .monospace(),
                        );
                        let origine = match &mat.kind {
                            crate::core::glass::MediumKind::Verre { formule: Some(_), .. } => {
                                format!("{} (Sellmeier / .agf)", mat.catalogue)
                            }
                            crate::core::glass::MediumKind::Verre { .. } => {
                                tr!("modèle nd/Vd (Cauchy)", "nd/Vd model (Cauchy)", "nd/Vd-Modell (Cauchy)").to_string()
                            }
                            _ => String::new(),
                        };
                        ui.label(RichText::new(origine).monospace().color(COL_DOS_GRAY));
                        ui.end_row();
                    }
                });
        });
    }
}

/// Couleur d'une longueur d'onde pour les courbes (spectre visible, éclaircie sur fond noir)
pub(super) fn couleur_spectre(longueur_onde_nm: f64) -> Color32 {
    let (r, g, b) = crate::core::spectre::couleur_spectrale(longueur_onde_nm);
    Color32::from_rgb((55.0 + 200.0 * r) as u8, (55.0 + 200.0 * g) as u8, (55.0 + 200.0 * b) as u8)
}


#[cfg(test)]
mod tests {
    #[test]
    fn texte_du_bouton_de_mise_a_jour() {
        use super::*;
        assert_eq!(EtatMaj::AJour.bouton().0.trim(), "À jour");
        let v = VersionDisponible { version: "9.9.9".into(), page: String::new(), deb: None };
        assert_eq!(EtatMaj::Disponible(v).bouton().0.trim(), "Mise à jour disponible");
        assert_eq!(EtatMaj::Erreur("hors ligne".into()).bouton().0.trim(), "Mise à jour");
        // Au démarrage, avant la réponse de GitHub, rien n'est affirmé
        let app = FreeOpticalGuiApp::nouveau(OpticalSystem::doublet_achromatique_defaut());
        assert!(matches!(app.etat_maj, EtatMaj::Recherche));

        // Vérification impossible (désactivée, ici dans les tests) : texte neutre, pas « Vérification… »
        let ctx = egui::Context::default();
        let mut app = app;
        app.suivre_verification_maj(&ctx);
        assert_eq!(app.etat_maj.bouton().0.trim(), "Mise à jour");
        // Réponse de la vérification discrète : version plus récente, puis système à jour
        for (reponse, attendu) in [(Some("9.9.9"), "Mise à jour disponible"), (None, "À jour")] {
            let (e, r) = mpsc::channel();
            e.send(reponse.map(|v| VersionDisponible { version: v.into(), page: String::new(), deb: None })).unwrap();
            app.verif_maj = Some(r);
            app.suivre_verification_maj(&ctx);
            assert_eq!(app.etat_maj.bouton().0.trim(), attendu);
            assert!(app.verif_maj.is_none());
        }
        assert!(app.version_disponible().is_none());
        // Sans réseau (canal fermé sans réponse) : texte neutre
        app.etat_maj = EtatMaj::Recherche;
        let (e, r) = mpsc::channel::<Option<VersionDisponible>>();
        drop(e);
        app.verif_maj = Some(r);
        app.suivre_verification_maj(&ctx);
        assert_eq!(app.etat_maj.bouton().0.trim(), "Mise à jour");
    }

    #[test]
    fn icone_de_fenetre_lisible() {
        let icone = eframe::icon_data::from_png_bytes(include_bytes!(
            "../../assets/icons/freeoptical-256.png"
        ))
        .unwrap();
        assert_eq!((icone.width, icone.height), (256, 256));
    }
}
