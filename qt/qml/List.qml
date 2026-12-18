import QtQuick
import QtQuick.Layouts
import adamite

// A list, which scrolls unless it's whole. Long ones only have the rows that show.
ListView {
    id: list
    property string name
    property bool whole: false
    readonly property var about: Look.ui.lists[name] ?? {changes: 0, count: 0, chosen: -1, at: 0, label: ""}
    readonly property int changes: about.changes
    readonly property bool here: Look.ui.focus === "List(" + name + ")"
    readonly property int at: about.at
    property var lines: []
    Layout.fillWidth: true
    Layout.fillHeight: !whole
    Layout.minimumHeight: whole ? contentHeight : 170
    implicitHeight: 170
    visible: !whole || about.count > 0
    interactive: !whole
    boundsBehavior: Flickable.StopAtBounds
    clip: true
    model: lines.length
    focus: here
    activeFocusOnTab: false
    keyNavigationEnabled: false
    currentIndex: -1
    highlightFollowsCurrentItem: false
    onChangesChanged: lines = JSON.parse(App.rows(name))
    onHereChanged: if (here) forceActiveFocus()
    onAtChanged: positionViewAtIndex(at, ListView.Contain)
    onHeightChanged: if (here) positionViewAtIndex(at, ListView.Contain)
    Component.onCompleted: {
        lines = JSON.parse(App.rows(name))
        forceLayout()
        positionViewAtIndex(at, ListView.Center)
    }
    Rectangle {
        z: -1
        visible: !list.whole
        width: list.width
        height: list.height
        radius: 14
        color: Look.card
        parent: list
    }
    Accessible.role: Accessible.List
    Accessible.name: about.label
    delegate: Rectangle {
        id: row
        required property int index
        readonly property var line: list.lines[index] ?? {title: "", about: ""}
        width: list.width
        height: Math.max(48, content.implicitHeight + (line.about ? 24 : 8))
        radius: 10
        color: list.about.chosen === index ? Look.chosen : "transparent"
        border { width: list.here && Look.ui.ring && list.at === index ? 3 : 0; color: "white" }
        Accessible.role: Accessible.ListItem
        Accessible.name: line.title + ". " + line.about
        Accessible.selected: list.about.chosen === index
        Accessible.onPressAction: App.pressRow(list.name, index)
        RowLayout {
            id: content
            anchors { left: parent.left; right: parent.right; margins: 14; verticalCenter: parent.verticalCenter }
            spacing: 14
            Rectangle {
                visible: !!row.line.color
                implicitWidth: 14
                implicitHeight: 14
                radius: 4
                color: row.line.color ?? "transparent"
            }
            Loader {
                active: typeof row.line.signal === "number"
                visible: active
                sourceComponent: Icon { name: "wifi-" + row.line.signal }
            }
            ColumnLayout {
                spacing: 2
                Label { text: row.line.title; font.bold: !!row.line.about; Accessible.ignored: true }
                Label { text: row.line.about; color: Look.dim; Accessible.ignored: true }
            }
            Loader {
                active: !!row.line.secured
                visible: active
                sourceComponent: Icon { name: "lock"; size: 18; color: Look.dim }
            }
            Loader {
                active: !!row.line.connected
                visible: active
                sourceComponent: Icon { name: "check"; size: 20; color: Look.accent }
            }
        }
        TapHandler {
            gesturePolicy: TapHandler.ReleaseWithinBounds
            onTapped: App.pressRow(list.name, row.index)
        }
    }
}
