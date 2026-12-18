use std::env;

use adamite_installer::ui;
use gtk::{gdk, glib};

fn main() {
    // SAFETY: there's no other thread yet that could read them meanwhile.
    unsafe {
        // Getting a graphics card ready takes up to 0.6 s, and these pages don't need one.
        if env::var_os("GSK_RENDERER").is_none() {
            env::set_var("GSK_RENDERER", "cairo");
        }
        // Or libadwaita loads its light style first, and then the dark one below.
        env::set_var("ADW_DEBUG_COLOR_SCHEME", "prefer-dark");
    }
    // The window's app ID, which compositors match on. Without it, GTK calls it "GTK Application".
    glib::set_prgname(Some("adamite-installer"));
    if let Err(e) = adw::init() {
        eprintln!("can't open a window: {e}");
        // The service starts Fedora's installer then.
        std::process::exit(1);
    }
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    let display = gdk::Display::default().expect("GTK started without a display");
    for style in [adamite_keyboard::keyboard::STYLE, include_str!("style.css")] {
        let css = gtk::CssProvider::new();
        css.load_from_string(style);
        let priority = gtk::STYLE_PROVIDER_PRIORITY_APPLICATION;
        gtk::style_context_add_provider_for_display(&display, &css, priority);
    }
    ui::open();
    glib::MainLoop::new(None, false).run();
}
