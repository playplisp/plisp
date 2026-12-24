//! Entry points for calc-sim. The app itself lives in `app.rs`, shared by both.

/// The std meter (CONTRACTS §18.3, §7.5): on native and wasm32 alike, calc-core's blocks (those
/// allocated inside a `mem::Scope`, which `app.rs` opens around every calc-core call) count toward
/// the device's 256 KB budget. egui's own allocations are outside any scope and never count.
#[global_allocator]
static HEAP: calc_core::mem::Metered<std::alloc::System> =
    calc_core::mem::Metered::new(std::alloc::System);

/// Native desktop entry.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    // Native modules' wasm builds behind `plisp.native.<name>` (CADR-0203).
    calc_sim::native_wasm::install();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `--theme <id>` (or `--theme=<id>`): the site theme (GRW1-T2); default `vapor-arcade`.
    let theme = calc_sim::theme::from_param(calc_sim::app::theme_arg(&args));
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("calc-sim")
            // The 128x64 panel (CADR-0046) and the device body (GRW1-T2) make the face about
            // 790 pt tall (face v2), below a header of about 36 pt; 1240 pt wide holds the face (922) and the panel.
            .with_inner_size([1240.0, 900.0])
            .with_min_inner_size([960.0, 800.0]),
        ..Default::default()
    };
    eframe::run_native(
        "calc-sim",
        options,
        Box::new(move |_cc| {
            let mut app = calc_sim::CalcSimApp::new();
            // `--screen panel`: the panel's own logical screen (SCR1-T6).
            app.set_logical_screen(
                args.windows(2)
                    .any(|a| a[0] == "--screen" && a[1] == "panel"),
            );
            // `--panel <id>` (or `--panel fstn`, the case-study unit, CADR-0210).
            if let Some(a) = args.windows(2).find(|a| a[0] == "--panel") {
                app.set_panel_param(&a[1]);
            }
            app.set_theme(theme);
            // `--book <DIR>` (or `--book sample`): open a converted book in Reader (PLI-360).
            if let Some(a) = args.windows(2).find(|a| a[0] == "--book") {
                match app.load_book_arg(&a[1]) {
                    Ok(title) => eprintln!("calc-sim: book {title:?} is in the menu as Reader"),
                    Err(why) => {
                        eprintln!("calc-sim: --book {}: {why}", a[1]);
                        std::process::exit(2);
                    }
                }
            }
            Ok(Box::new(app))
        }),
    )
}

/// Web entry: draws into `<canvas id="calc_canvas">` from `index.html`.
#[cfg(target_arch = "wasm32")]
fn main() {
    use eframe::wasm_bindgen::JsCast as _;
    wasm_bindgen_futures::spawn_local(async {
        // Creating the runner installs the panic hook, so do it first.
        let runner = eframe::WebRunner::new();
        calc_sim::native_wasm::install();
        let document = web_sys::window()
            .and_then(|w| w.document())
            .expect("no document");
        let canvas = document
            .get_element_by_id("calc_canvas")
            .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            .expect("index.html must contain <canvas id=\"calc_canvas\">");
        // `index.html?embed=1` is the embed (docs/design/sim-embed-api.md §2): the face only, no
        // storage, and a `postMessage` listener. Without it the page is the plain web sim.
        // `embed.html` marks its canvas `data-embed`; `index.html?embed=1` is the same thing.
        let mut params = calc_sim::embed_web::params();
        // `data-embed="1"` exactly: the same test as `keys.js` (`calcSimEmbed`), which must agree
        // with this one, or Tab would be trapped again in a page that one side calls an embed.
        params.embed |= canvas.get_attribute("data-embed").as_deref() == Some("1");
        let embed = params.embed;
        // In a cross-origin frame the browser blocks focus() without a user gesture (and logs it),
        // so calc-sim does not call it in the embed: the person clicks the frame to type (design
        // §2). eframe's own text agent still calls focus once at start (`TextAgent::attach`);
        // the browser blocks and logs that one too, and it is harmless (the first frame focuses
        // the canvas instead).
        if !embed {
            let _ = canvas.focus();
        }
        let result = runner
            .start(
                canvas.clone(),
                eframe::WebOptions::default(),
                Box::new(move |cc| {
                    cc.egui_ctx.set_fonts(calc_sim::fonts::web());
                    if params.embed {
                        Ok(Box::new(calc_sim::embed_web::EmbedWebApp::start(
                            &cc.egui_ctx,
                            &params,
                        )))
                    } else {
                        let mut app = calc_sim::CalcSimApp::new();
                        // `?screen=panel`: the panel's own logical screen (SCR1-T6).
                        app.set_logical_screen(params.logical_screen);
                        if let Some(id) = params.panel.as_deref() {
                            app.set_panel_param(id);
                        }
                        if let Some(clip) = params.wheel_clip {
                            app.set_wheel_clip(clip);
                        }
                        // `?theme=<id>` on the plain web sim too (GRW1-T2).
                        app.set_theme(calc_sim::theme::from_param(params.theme.as_deref()));
                        // `?book=sample`: the sample book (PLI-360). Dropping a book's files on the page works too.
                        if let Some(b) = params.book.as_deref() {
                            if let Err(why) = app.load_book_arg(b) {
                                app.set_book_note(format!("?book={b}: {why}"));
                            }
                        }
                        Ok(Box::new(app))
                    }
                }),
            )
            .await;
        // No keyboard trap (WCAG 2.1.2, design §2): eframe puts a hidden text `<input>` (its text
        // agent) right after the canvas, so a forward Tab from the canvas would land there, still
        // inside the frame. The embed has no text widget, so that input leaves the tab order;
        // Tab then leaves the frame. (Shift+Tab and the Tab default itself: `keys.js`.)
        if embed
            && result.is_ok()
            && let Some(agent) = canvas.next_element_sibling()
            && agent.tag_name().eq_ignore_ascii_case("input")
        {
            let _ = agent.set_attribute("tabindex", "-1");
        }
        if let Err(e) = result {
            if let Ok(p) = document.create_element("p") {
                p.set_text_content(Some(&format!("calc-sim could not start: {e:?}")));
                let _ = p.set_attribute("style", "color:#c4f2d6;font:16px monospace;padding:16px");
                let _ = canvas.replace_with_with_node_1(&p);
            }
        }
    });
}
