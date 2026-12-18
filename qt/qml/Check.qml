import QtQuick
import QtQuick.Layouts
import adamite

Item {
    id: check
    property string name
    property string label
    property bool on
    readonly property bool here: Look.ui.focus === name
    Layout.fillWidth: true
    implicitHeight: Math.max(46, line.implicitHeight + 12)
    focus: here
    onHereChanged: if (here) forceActiveFocus()
    Accessible.role: Accessible.CheckBox
    Accessible.name: label
    Accessible.checked: on
    Accessible.onToggleAction: App.press(name)
    RowLayout {
        id: line
        anchors { left: parent.left; right: parent.right; margins: 8; verticalCenter: parent.verticalCenter }
        spacing: 12
        Rectangle {
            implicitWidth: 24
            implicitHeight: 24
            radius: 7
            color: check.on ? Look.accent : "transparent"
            border { width: check.on ? 0 : 2; color: Look.dim }
            Icon {
                anchors.centerIn: parent
                visible: check.on
                name: "check"
                size: 18
                color: Look.background
            }
        }
        Label { text: check.label; Accessible.ignored: true }
    }
    Rectangle {
        anchors.fill: parent
        visible: check.here && Look.ui.ring
        radius: 10
        color: "transparent"
        border { width: 3; color: "white" }
    }
    TapHandler {
        gesturePolicy: TapHandler.ReleaseWithinBounds
        onTapped: App.press(check.name)
    }
}
