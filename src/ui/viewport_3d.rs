use crate::{
    core::{formes, glass::MediumKind, raytracer::tracer_grille_hexapolaire, types::Point3, zones},
    ui::{
        app::AppState,
        theme::{DOS_BG, DOS_CYAN, DOS_GREEN, DOS_MAGENTA, DOS_WHITE, DOS_YELLOW},
    },
};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    symbols::Marker,
    text::{Line, Span},
    widgets::{
        Paragraph,
        canvas::{Canvas, Line as CanvasLine},
    },
};

/// Projette un point 3D `(x, y, z)` (centré autour de `centre` = (z, y)) en coordonnées 2D écran `(u, v)`
/// selon les angles d'observation isométriques `(yaw_deg, pitch_deg)`.
fn projeter_isometrique(
    p: Point3,
    centre: (f64, f64),
    yaw_rad: f64,
    pitch_rad: f64,
) -> (f64, f64) {
    let x = p.x;
    let y = p.y - centre.1;
    let z = p.z - centre.0;

    // Rotation autour de l'axe vertical Y (Yaw / Lacet)
    let x1 = z * yaw_rad.cos() + x * yaw_rad.sin();
    let z1 = -z * yaw_rad.sin() + x * yaw_rad.cos();
    let y1 = y;

    // Rotation d'inclinaison (Pitch / Tangage)
    let u = x1;
    let v = y1 * pitch_rad.cos() - z1 * pitch_rad.sin();
    (u, v)
}

/// Dessine la projection 3D isométrique filaire (wireframe) orientable des lentilles et du faisceau 3D
pub fn dessiner_filaire_3d(f: &mut Frame, zone: Rect, app: &AppState) {
    let sys = &app.systeme;
    let positions_z = sys.positions_z_sommets();
    let reperes = sys.reperes();
    let zones_sys = zones::zones(sys);
    let formes_sys = formes::formes(sys, &zones_sys);
    let ([z_min_sys, z_max_sys, y_min_sys, y_max_sys], max_sd) = zones::cadrage(sys, &zones_sys);
    let z_max = (z_max_sys - z_min_sys).max(20.0);
    let centre = (0.5 * (z_min_sys + z_max_sys), 0.5 * (y_min_sys + y_max_sys));

    let etendue_x = (z_max * 0.65).max(max_sd * 2.0);
    let etendue_y = (max_sd * 1.8).max(z_max * 0.30).max(0.6 * (y_max_sys - y_min_sys));

    let yaw_rad = app.angle_3d_yaw_deg.to_radians();
    let pitch_rad = app.angle_3d_pitch_deg.to_radians();

    // Faisceau 3D hexapolaire (1 + 6 + 12 = 19 rayons)
    let faisceau_3d = tracer_grille_hexapolaire(sys, 0.0, 0.0, 2, sys.longueur_onde_ref_nm);

    let canvas = Canvas::default()
        .background_color(DOS_BG)
        .marker(Marker::Braille)
        .x_bounds([-etendue_x, etendue_x])
        .y_bounds([-etendue_y, etendue_y])
        .paint(move |ctx| {
            // 1. Faisceau de rayons 3D (en cyan rétro)
            for tr in &faisceau_3d {
                let mut prev = projeter_isometrique(tr.rayon_initial.origine, centre, yaw_rad, pitch_rad);
                for hit in &tr.impacts {
                    let curr = projeter_isometrique(hit.point_global, centre, yaw_rad, pitch_rad);
                    ctx.draw(&CanvasLine {
                        x1: prev.0,
                        y1: prev.1,
                        x2: curr.0,
                        y2: curr.1,
                        color: DOS_CYAN,
                    });
                    prev = curr;
                }
            }

            // 2. Maillage filaire 3D (anneaux et méridiens) de chaque surface
            let nb_seg_cercle = 32;
            let nb_seg_meridien = 20;

            // Pièces à leur vraie forme : bords des deux faces, trou, méridiens
            for f in &formes_sys {
                let miroir = f.arriere.is_none();
                let [avant, arriere] = f.bords(sys, &reperes, &zones_sys);
                let couleur = if f.avant == app.ligne_selectionnee {
                    DOS_YELLOW
                } else if miroir {
                    DOS_MAGENTA
                } else {
                    DOS_GREEN
                };
                let mut lignes: Vec<(Vec<Point3>, _)> = Vec::new();
                let pas = (avant.len() / 8).max(1);
                lignes.extend(avant.iter().zip(&arriere).step_by(pas).map(|(a, b)| (vec![*a, *b], DOS_WHITE)));
                lignes.push((arriere, DOS_WHITE));
                lignes.extend(f.bords_trou(sys, &reperes, &zones_sys).into_iter().flatten().map(|b| (b, couleur)));
                lignes.extend(f.meridiens(sys, &reperes, &zones_sys).into_iter().map(|m| (m, couleur)));
                lignes.push((avant, couleur));
                for (l, color) in lignes {
                    for w in l.windows(2) {
                        let (a, b) = (projeter_isometrique(w[0], centre, yaw_rad, pitch_rad), projeter_isometrique(w[1], centre, yaw_rad, pitch_rad));
                        ctx.draw(&CanvasLine { x1: a.0, y1: a.1, x2: b.0, y2: b.1, color });
                    }
                }
            }

            for (idx, (surf, &z_sommet)) in sys.surfaces.iter().zip(positions_z.iter()).enumerate() {
                if surf.est_coupure() || formes_sys.iter().any(|f| f.avant == idx || (f.arriere == Some(idx) && !formes::est_cube(surf))) {
                    continue;
                }
                let rep = reperes[idx];
                let zone = zones_sys[idx];
                let sd = zone.rayon;
                let mat = sys.catalogue.resoudre(&surf.verre);
                let couleur = if idx == app.ligne_selectionnee {
                    DOS_YELLOW
                } else if mat.est_miroir() {
                    DOS_MAGENTA
                } else {
                    DOS_GREEN
                };

                let comm_up = surf.commentaire.to_uppercase();
                let est_cube = comm_up.contains("CUBE")
                    || comm_up.contains("SEPARAT")
                    || comm_up.contains("SÉPARAT")
                    || comm_up.contains("HYPOT");

                if est_cube {
                    // Rendu 3D d'une face carrée [-sd, +sd] x [-sd, +sd] pour un Cube Séparateur
                    let coins = [
                        Point3::new(-sd, -sd, z_sommet),
                        Point3::new(sd, -sd, z_sommet),
                        Point3::new(sd, sd, z_sommet),
                        Point3::new(-sd, sd, z_sommet),
                        Point3::new(-sd, -sd, z_sommet),
                    ];
                    for fen in coins.windows(2) {
                        let (u1, v1) = projeter_isometrique(fen[0], centre, yaw_rad, pitch_rad);
                        let (u2, v2) = projeter_isometrique(fen[1], centre, yaw_rad, pitch_rad);
                        ctx.draw(&CanvasLine {
                            x1: u1,
                            y1: v1,
                            x2: u2,
                            y2: v2,
                            color: couleur,
                        });
                    }
                } else {
                    // Anneau périphérique (r = SD) et anneau intermédiaire (r = 0.55 * SD) pour une lentille circulaire
                    for &facteur_r in &[1.0, 0.55] {
                        let r = sd * facteur_r;
                        let mut pt_prec: Option<(f64, f64)> = None;
                        for k in 0..=nb_seg_cercle {
                            let theta =
                                2.0 * std::f64::consts::PI * (k as f64) / (nb_seg_cercle as f64);
                            let Some(p3) = zone.point(surf, &rep, r * theta.cos(), r * theta.sin()) else {
                                continue;
                            };
                            let proj = projeter_isometrique(p3, centre, yaw_rad, pitch_rad);
                            if let Some((up, vp)) = pt_prec {
                                ctx.draw(&CanvasLine {
                                    x1: up,
                                    y1: vp,
                                    x2: proj.0,
                                    y2: proj.1,
                                    color: couleur,
                                });
                            }
                            pt_prec = Some(proj);
                        }
                    }

                    // Deux méridiens croisés (plan XZ et plan YZ) sur la calotte
                    for &(cos_a, sin_a) in &[(1.0, 0.0), (0.0, 1.0)] {
                        let mut pt_prec: Option<(f64, f64)> = None;
                        for k in 0..=nb_seg_meridien {
                            let r_signe = -sd + 2.0 * sd * (k as f64) / (nb_seg_meridien as f64);
                            if let Some(p3) = zone.point(surf, &rep, r_signe * cos_a, r_signe * sin_a) {
                                let proj = projeter_isometrique(p3, centre, yaw_rad, pitch_rad);
                                if let Some((up, vp)) = pt_prec {
                                    ctx.draw(&CanvasLine {
                                        x1: up,
                                        y1: vp,
                                        x2: proj.0,
                                        y2: proj.1,
                                        color: couleur,
                                    });
                                }
                                pt_prec = Some(proj);
                            }
                        }
                    }
                }

                // Arêtes longitudinales pour relier les faces en verre (Cube Séparateur ou Lentille)
                let suivante = zones::surface_suivante(sys, idx).filter(|_| matches!(mat.kind, MediumKind::Verre { .. }));
                if let Some(suiv) = suivante {
                    let surf_suiv = &sys.surfaces[suiv];
                    let z_suiv = positions_z[suiv];
                    let zone_suiv = zones_sys[suiv];
                    let sd_suiv = zone_suiv.rayon;
                    if est_cube {
                        // 4 arêtes longitudinales du cube + plan séparateur diagonal à 45° en magenta
                        for &(sx, sy) in &[(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                            let p_a = Point3::new(sx * sd, sy * sd, z_sommet);
                            let p_b = Point3::new(sx * sd_suiv, sy * sd_suiv, z_suiv);
                            let (u1, v1) = projeter_isometrique(p_a, centre, yaw_rad, pitch_rad);
                            let (u2, v2) = projeter_isometrique(p_b, centre, yaw_rad, pitch_rad);
                            ctx.draw(&CanvasLine {
                                x1: u1,
                                y1: v1,
                                x2: u2,
                                y2: v2,
                                color: DOS_WHITE,
                            });
                        }
                        // Diagonale séparatrice 3D à 45° à l'intérieur du cube
                        for &sx in &[-1.0, 1.0] {
                            let p_d1 = Point3::new(sx * sd, -sd, z_sommet);
                            let p_d2 = Point3::new(sx * sd_suiv, sd_suiv, z_suiv);
                            let (u1, v1) = projeter_isometrique(p_d1, centre, yaw_rad, pitch_rad);
                            let (u2, v2) = projeter_isometrique(p_d2, centre, yaw_rad, pitch_rad);
                            ctx.draw(&CanvasLine {
                                x1: u1,
                                y1: v1,
                                x2: u2,
                                y2: v2,
                                color: DOS_MAGENTA,
                            });
                        }
                    } else {
                        for k in 0..8 {
                            let theta = 2.0 * std::f64::consts::PI * (k as f64) / 8.0;
                            let (Some(p_a), Some(p_b)) = (
                                zone.point(surf, &rep, sd * theta.cos(), sd * theta.sin()),
                                zone_suiv.point(surf_suiv, &reperes[suiv], sd_suiv * theta.cos(), sd_suiv * theta.sin()),
                            ) else {
                                continue;
                            };
                            let (u1, v1) = projeter_isometrique(p_a, centre, yaw_rad, pitch_rad);
                            let (u2, v2) = projeter_isometrique(p_b, centre, yaw_rad, pitch_rad);
                            ctx.draw(&CanvasLine {
                                x1: u1,
                                y1: v1,
                                x2: u2,
                                y2: v2,
                                color: DOS_WHITE,
                            });
                        }
                    }
                }
            }
        });

    f.render_widget(canvas, zone);

    // Indication des touches de rotation 3D
    if zone.height > 2 && zone.width > 50 {
        let info_rect = Rect {
            x: zone.x + 1,
            y: zone.y,
            width: zone.width.saturating_sub(2).min(80),
            height: 1,
        };
        let info = Paragraph::new(Line::from(vec![
            Span::styled(
                trf!(
                    "Rotation 3D [Touches H/L: Lacet {:.0}° | J/K: Tangage {:.0}°]  ", "3D rotation [Keys H/L: yaw {:.0}° | J/K: pitch {:.0}°]  ", "3D-Drehung [Tasten H/L: Gieren {:.0}° | J/K: Nicken {:.0}°]  ",
                    app.angle_3d_yaw_deg, app.angle_3d_pitch_deg
                ),
                Style::default().fg(DOS_YELLOW),
            ),
            Span::styled("── ", Style::default().fg(DOS_GREEN)),
            Span::styled(tr!("Maillage Lentilles  ", "Lens mesh  ", "Linsennetz  "), Style::default().fg(DOS_WHITE)),
            Span::styled("── ", Style::default().fg(DOS_CYAN)),
            Span::styled(tr!("Faisceau 3D", "3D beam", "3D-Strahlenbündel"), Style::default().fg(DOS_WHITE)),
        ]));
        f.render_widget(info, info_rect);
    }
}
