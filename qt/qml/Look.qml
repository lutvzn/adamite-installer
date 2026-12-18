pragma Singleton
import QtQuick
import adamite

// Colors and sizes, as in ../../src/style.css, and what there is to show.
QtObject {
    readonly property var ui: JSON.parse(App.ui)
    readonly property var fixed: JSON.parse(App.fixed())

    readonly property color background: "#121716"
    readonly property color text: "#dde4e2"
    readonly property color dim: "#99dde4e2"
    readonly property color card: "#1e2524"
    readonly property color accent: "#40e0d0"
    readonly property color chosen: "#4040e0d0"
    readonly property color button: "#1affffff"
    readonly property color line: "#12ffffff"
    readonly property color danger: "#9f2b2b"
    readonly property int size: 17

    // False if whatever has the focus should get the key.
    function key(event, down) {
        const names = {
            [Qt.Key_Up]: "Up", [Qt.Key_Down]: "Down", [Qt.Key_Left]: "Left", [Qt.Key_Right]: "Right",
            [Qt.Key_Tab]: "Tab", [Qt.Key_Backtab]: "BackTab", [Qt.Key_Return]: "Enter",
            [Qt.Key_Enter]: "Enter", [Qt.Key_Space]: "Space", [Qt.Key_Escape]: "Escape"
        }
        // Real keyboards send Backtab, but not every virtual one does.
        const back = event.key === Qt.Key_Tab && event.modifiers & Qt.ShiftModifier
        const name = back ? "BackTab" : names[event.key]
        // While a key is held, Qt says that it's let go before every repetition.
        event.accepted = name !== undefined && (!down && event.isAutoRepeat || App.key(name, down))
    }
}
