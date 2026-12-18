use cxx_qt_build::{CxxQtBuilder, QmlFile, QmlModule};

fn main() {
    let files = [
        "Button", "Check", "Field", "Icon", "Keyboard", "Label", "List", "Main", "Page", "Power",
        "Slider",
    ];
    let files = files.map(|name| QmlFile::from(format!("qml/{name}.qml")));
    let look = QmlFile::from("qml/Look.qml").singleton(true);
    let module = QmlModule::new("adamite").qml_files(files).qml_file(look);
    CxxQtBuilder::new_qml_module(module)
        .file("src/bridge.rs")
        .qt_module("Quick")
        .qrc("qml/pictures.qrc")
        .build();
}
