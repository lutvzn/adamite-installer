//! The installer's window, drawn with Qt Quick. What it does is in ../src/model.rs, and qml/ is what it
//! looks like: Qt Quick has no other language for that.

mod bridge;

use std::{env, fs};

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QString, QUrl};

/// shortcut: some virtual machines have this without 3D, look at what OpenGL says if they're too slow.
fn has_graphics_card() -> bool {
    let name = |entry: fs::DirEntry| entry.file_name().to_string_lossy().starts_with("renderD");
    fs::read_dir("/dev/dri").is_ok_and(|cards| cards.flatten().any(name))
}

fn main() {
    // Without a card, OpenGL would need several processor cores. This draws at most 60 pictures a second.
    if !has_graphics_card() && env::var_os("QT_QUICK_BACKEND").is_none() {
        // SAFETY: there's no other thread yet that could read it meanwhile.
        unsafe { env::set_var("QT_QUICK_BACKEND", "software") };
    }
    let mut app = QGuiApplication::new();
    QGuiApplication::set_desktop_file_name(&QString::from("adamite-installer"));
    let mut engine = QQmlApplicationEngine::new();
    if let Some(mut engine) = engine.as_mut() {
        let failed = engine.as_mut().on_object_creation_failed(|_, _| {
            // The service starts Fedora's installer then.
            std::process::exit(1);
        });
        failed.release();
        engine.load(&QUrl::from("qrc:/qt/qml/adamite/qml/Main.qml"));
    }
    if let Some(app) = app.as_mut() {
        app.exec();
    }
}
