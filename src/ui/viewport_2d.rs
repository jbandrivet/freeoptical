use crate::{
    core::{formes, glass::MediumKind, raytracer::tracer_eventail_meridional, zones},
    ui::{
        app::AppState,
        theme::{DOS_BG, DOS_CYAN, DOS_GREEN, DOS_MAGENTA, DOS_TEXT, DOS_WHITE, DOS_YELLOW},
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

/// Dessine la coupe transversale 2D (plan méridien YZ) du système optique et le tracé des rayons
pub fn dessiner_coupe_2d(f: &mut Frame, zone: Rect, app: &AppState) {
    let sys = &app.systeme;
    let positions_z = sys.positions_z_sommets();
    let reperes = sys.reperes();
    let zones_sys = zones::zones(sys);
    let (mut cadre, max_sd) = zones::cadrage(sys, &zones_sys);
    // Vraies formes des pièces : corps des miroirs, bords des lentilles
    let formes_sys = formes::formes(sys, &zones_sys);
    let coupes: Vec<_> = formes_sys.iter().map(|f| f.coupes(sys, &reperes, &zones_sys)).collect();
    for c in &coupes {
        formes::etendre(&mut cadre, c);
    }
    let [z_min_sys, z_max_sys, y_min_sys, y_max_sys] = cadre;
    let axe_replie = sys.a_des_coupures().then(|| zones::axe(sys, &zones_sys));

    let z_min = z_min_sys - 18.0;
    let z_max = z_max_sys.max(z_min_sys + 20.0) + 8.0;
    let y_milieu = 0.5 * (y_min_sys + y_max_sys);
    let y_lim = (max_sd * 1.35).max(0.6 * (y_max_sys - y_min_sys));

    // Pré-calcul des éventails de rayons méridiens (champ sur l'axe 0° et champ hors-axe éventuel)
    let rayons_axe = tracer_eventail_meridional(
        sys,
        0.0,
        app.nb_rayons_2d,
        sys.longueur_onde_ref_nm,
    );
    let rayons_champ = if sys.champs_deg.len() > 1 && sys.champs_deg[1].1.abs() > 0.01 {
        Some(tracer_eventail_meridional(
            sys,
            sys.champs_deg[1].1,
            5,
            sys.longueur_onde_ref_nm,
        ))
    } else {
        None
    };

    let canvas = Canvas::default()
        .background_color(DOS_BG)
        .marker(Marker::Braille)
        .x_bounds([z_min, z_max])
        .y_bounds([y_milieu - y_lim, y_milieu + y_lim])
        .paint(move |ctx| {
            // 1. Axe optique (Y = 0), ou ligne brisée qui suit les ruptures de repère
            if let Some(axe) = &axe_replie {
                let mut prec = (z_min, 0.0);
                for o in axe {
                    ctx.draw(&CanvasLine { x1: prec.0, y1: prec.1, x2: o.z, y2: o.y, color: DOS_TEXT });
                    prec = (o.z, o.y);
                }
            } else {
                ctx.draw(&CanvasLine {
                    x1: z_min,
                    y1: 0.0,
                    x2: z_max,
                    y2: 0.0,
                    color: DOS_TEXT,
                });
            }

            // 2. Rayons hors-axe (en vert phosphore si présents)
            if let Some(ref eventail_hors_axe) = rayons_champ {
                for tr in eventail_hors_axe {
                    let mut p_prec = (tr.rayon_initial.origine.z, tr.rayon_initial.origine.y);
                    for hit in &tr.impacts {
                        let p_curr = (hit.point_global.z, hit.point_global.y);
                        ctx.draw(&CanvasLine {
                            x1: p_prec.0,
                            y1: p_prec.1,
                            x2: p_curr.0,
                            y2: p_curr.1,
                            color: DOS_GREEN,
                        });
                        p_prec = p_curr;
                    }
                }
            }

            // 3. Rayons sur l'axe (en cyan vif DOS)
            for tr in &rayons_axe {
                let mut p_prec = (tr.rayon_initial.origine.z, tr.rayon_initial.origine.y);
                for hit in &tr.impacts {
                    let p_curr = (hit.point_global.z, hit.point_global.y);
                    ctx.draw(&CanvasLine {
                        x1: p_prec.0,
                        y1: p_prec.1,
                        x2: p_curr.0,
                        y2: p_curr.1,
                        color: DOS_CYAN,
                    });
                    p_prec = p_curr;
                }
            }

            // 4. Profils 2D des dioptres et fermeture des bords de lentilles
            let nb_pas_profil = 36;
            let mut ligne = |pts: &[(f64, f64)], color| {
                for w in pts.windows(2) {
                    ctx.draw(&CanvasLine { x1: w[0].0, y1: w[0].1, x2: w[1].0, y2: w[1].1, color });
                }
            };
            for (forme, morceaux) in formes_sys.iter().zip(&coupes) {
                let bord = if forme.arriere.is_none() { DOS_MAGENTA } else { DOS_WHITE };
                let couleur = |i: usize| if i == app.ligne_selectionnee { DOS_YELLOW } else { bord };
                for c in morceaux {
                    for k in [0, c.avant.len() - 1] {
                        ligne(&[c.avant[k], c.arriere[k]], bord);
                    }
                    ligne(&c.arriere, forme.arriere.map_or(bord, couleur));
                    ligne(&c.avant, couleur(forme.avant));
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
                let couleur_surf = if idx == app.ligne_selectionnee {
                    DOS_YELLOW
                } else if mat.est_miroir() {
                    DOS_MAGENTA
                } else {
                    DOS_WHITE
                };

                let mut prev_pt: Option<(f64, f64)> = None;
                for k in 0..=nb_pas_profil {
                    let y = -sd + 2.0 * sd * (k as f64) / (nb_pas_profil as f64);
                    if let Some(g) = zone.point(surf, &rep, 0.0, y) {
                        if let Some((zp, yp)) = prev_pt {
                            ctx.draw(&CanvasLine {
                                x1: zp,
                                y1: yp,
                                x2: g.z,
                                y2: g.y,
                                color: couleur_surf,
                            });
                        }
                        prev_pt = Some((g.z, g.y));
                    }
                }

                // Si le milieu suivant est un verre réfractif (lentille ou cube séparateur),
                // on relie les bords haut et bas avec la surface suivante
                let suivante = zones::surface_suivante(sys, idx).filter(|_| matches!(mat.kind, MediumKind::Verre { .. }));
                if let Some(suiv) = suivante {
                    let surf_suiv = &sys.surfaces[suiv];
                    let z_suiv = positions_z[suiv];
                    let zone_suiv = zones_sys[suiv];
                    let bord = |signe: f64| {
                        zone.point(surf, &rep, 0.0, signe * sd)
                            .zip(zone_suiv.point(surf_suiv, &reperes[suiv], 0.0, signe * zone_suiv.rayon))
                    };
                    if let (Some(haut), Some(bas)) = (bord(1.0), bord(-1.0)) {
                        // Bords supérieur et inférieur
                        for (a, b) in [haut, bas] {
                            ctx.draw(&CanvasLine { x1: a.z, y1: a.y, x2: b.z, y2: b.y, color: DOS_WHITE });
                        }

                        // Si cette surface fait partie d'un Cube Séparateur, on trace la lame diagonale à 45°
                        let comm_up = surf.commentaire.to_uppercase();
                        let comm_suiv_up = surf_suiv.commentaire.to_uppercase();
                        if comm_up.contains("CUBE")
                            || comm_up.contains("SEPARAT")
                            || comm_up.contains("SÉPARAT")
                        {
                            // Si le cube est découpé en 2 demi-cubes (avec Hypoténuse au milieu),
                            // ou en un seul bloc, on trace la diagonale à 45° sur toute la largeur du cube
                            if comm_suiv_up.contains("HYPOT") && idx + 2 < sys.surfaces.len() {
                                let z_fin_cube = positions_z[idx + 2];
                                ctx.draw(&CanvasLine {
                                    x1: z_sommet,
                                    y1: -sd,
                                    x2: z_fin_cube,
                                    y2: sd,
                                    color: DOS_MAGENTA,
                                });
                            } else if !comm_up.contains("HYPOT") {
                                // Lame de (y = -sd, z min) à (y = +sd, z max), quel que soit le sens de parcours
                                ctx.draw(&CanvasLine {
                                    x1: z_sommet.min(z_suiv),
                                    y1: -sd,
                                    x2: z_sommet.max(z_suiv),
                                    y2: sd,
                                    color: DOS_MAGENTA,
                                });
                            }
                        }
                    }
                }
            }
        });

    f.render_widget(canvas, zone);

    // Légende superposée en haut à gauche de la vue 2D
    if zone.height > 2 && zone.width > 50 {
        let legende_rect = Rect {
            x: zone.x + 1,
            y: zone.y,
            width: zone.width.saturating_sub(2).min(78),
            height: 1,
        };
        let legende = Paragraph::new(Line::from(vec![
            Span::styled("── ", Style::default().fg(DOS_CYAN)),
            Span::styled(tr!("Rayons 0°  ", "Rays 0°  ", "Strahlen 0°  "), Style::default().fg(DOS_WHITE)),
            Span::styled("── ", Style::default().fg(DOS_GREEN)),
            Span::styled(tr!("Champ hors-axe  ", "Off-axis field  ", "Feld außeraxial  "), Style::default().fg(DOS_WHITE)),
            Span::styled("── ", Style::default().fg(DOS_YELLOW)),
            Span::styled(tr!("Surface active (LDE)", "Active surface (LDE)", "Aktive Fläche (LDE)"), Style::default().fg(DOS_WHITE)),
        ]));
        f.render_widget(legende, legende_rect);
    }
}
