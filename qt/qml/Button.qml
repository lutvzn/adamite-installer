import QtQuick
import QtQuick.Layouts
import adamite

Rectangle {
    id: button
    property string name
    property string label
    property string look
    property string icon
    property real iconSize: 24
    property real textSize: Look.size
    // The controller's button that presses it.
    property string badge
    property bool upright: false
    readonly property bool here: Look.ui.focus === name
    readonly property color ink: look === "main" ? Look.background : Look.text
    implicitWidth: Math.max(46, face.implicitWidth + 36)
    implicitHeight: Math.max(46, face.implicitHeight + 12)
    radius: 14
    color: look === "main" ? Look.accent : Look.button
    enabled: Look.ui.usable.includes(name)
    opacity: !enabled ? 0.4 : tap.pressed ? 0.7 : 1
    focus: here
    onHereChanged: if (here) forceActiveFocus()
    Accessible.role: Accessible.Button
    Accessible.name: label
    Accessible.onPressAction: App.press(name)
    GridLayout {
        id: face
        anchors.centerIn: parent
        width: Math.min(implicitWidth, button.width - 12)
        flow: button.upright ? GridLayout.TopToBottom : GridLayout.LeftToRight
        rowSpacing: 12
        columnSpacing: 10
        Icon {
            visible: button.upright
            Layout.alignment: Qt.AlignHCenter
            name: button.icon
            size: button.iconSize
            color: button.ink
        }
        Label {
            text: button.label
            color: button.ink
            font.pixelSize: button.textSize
            font.bold: true
            horizontalAlignment: Text.AlignHCenter
            Accessible.ignored: true
        }
        Icon {
            visible: button.icon !== "" && !button.upright
            name: button.icon
            size: button.iconSize
            color: button.ink
        }
        Rectangle {
            visible: button.badge !== "" && Look.ui.pad
            implicitWidth: 24
            implicitHeight: 24
            radius: 12
            color: "transparent"
            border { width: 2; color: button.ink }
            Text {
                anchors.centerIn: parent
                visible: button.badge !== "menu"
                text: button.badge
                color: button.ink
                font { pixelSize: 13; bold: true }
            }
            Icon {
                anchors.centerIn: parent
                visible: button.badge === "menu"
                name: "menu"
                size: 14
                color: button.ink
            }
        }
    }
    Rectangle {
        anchors.fill: parent
        visible: button.here && Look.ui.ring
        radius: parent.radius
        color: "transparent"
        border { width: 3; color: "white" }
    }
    TapHandler {
        id: tap
        gesturePolicy: TapHandler.ReleaseWithinBounds
        onTapped: App.press(button.name)
    }
}
