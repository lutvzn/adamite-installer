use adamite_installer::ui;
use gtk::{gdk, glib};

fn main() {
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
