import QtQuick
import QtQuick.Layouts
import adamite

Item {
    id: slider
    property bool room
    property real handle
    property bool fillsRight: false
    property string words
    readonly property bool here: Look.ui.focus === (room ? "Slider(Room)" : "Slider(Card)")
    Layout.fillWidth: true
    implicitHeight: 46
    focus: here
    onHereChanged: if (here) forceActiveFocus()
    Component.onCompleted: if (here) forceActiveFocus()
    Accessible.role: Accessible.Slider
    Accessible.name: "Size"
    Accessible.description: words
    Rectangle { y: 20; width: parent.width; height: 6; radius: 3; color: Look.button }
    Rectangle {
        x: slider.fillsRight ? parent.width * slider.handle : 0
        y: 20
        width: parent.width * (slider.fillsRight ? 1 - slider.handle : slider.handle)
        height: 6
        radius: 3
        color: Look.accent
    }
    Rectangle {
        x: parent.width * slider.handle - 14
        y: 9
        width: 28
        height: 28
        radius: 14
        color: "white"
    }
    Rectangle {
        anchors.fill: parent
        visible: slider.here && Look.ui.ring
        radius: 14
        color: "transparent"
        border { width: 3; color: "white" }
    }
    MouseArea {
        anchors.fill: parent
        preventStealing: true
        onPressed: mouse => App.slide(slider.room, mouse.x / width)
        onPositionChanged: mouse => App.slide(slider.room, mouse.x / width)
    }
}
