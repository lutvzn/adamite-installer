import QtQuick
import QtQuick.Layouts
import adamite

Window {
    id: window
    readonly property var ui: Look.ui
    title: "Install Adamite"
    width: 1280
    height: 800
    flags: Qt.Window | Qt.FramelessWindowHint
    visibility: Window.Maximized
    color: Look.background
    // Only restarting or turning off ends this, not a shortcut such as Alt+F4.
    onClosing: event => event.accepted = false
    // Scrolls to whatever has the focus, also when only a controller moves it.
    onActiveFocusItemChanged: Qt.callLater(reveal)
    function reveal() {
        const item = activeFocusItem
        if (item && pages.item && item !== pages.item)
            for (let up = item.parent; up; up = up.parent)
                if (up === pages.item)
                    pages.item.show(item)
    }

    Connections {
        target: pages.item
        function onContentHeightChanged() { Qt.callLater(window.reveal) }
        function onHeightChanged() { Qt.callLater(window.reveal) }
    }

    Item {
        id: keyboardFocus
        anchors.fill: parent
        focus: true
        Keys.onPressed: event => Look.key(event, true)
        Keys.onReleased: event => Look.key(event, false)
        Accessible.role: Accessible.Pane
        Connections {
            target: App
            function onAnnounced(words, now) {
                keyboardFocus.Accessible.announce(words, now ? Accessible.Assertive : Accessible.Polite)
            }
        }

        // On a large screen everything stays together, instead of the buttons going to the corners.
        ColumnLayout {
            id: middle
            anchors.horizontalCenter: parent.horizontalCenter
            y: Math.max(0, (keyboard.y - height) / 2)
            width: Math.min(1100, parent.width)
            height: Math.min(760, keyboard.y)
            spacing: 0
            RowLayout {
                Layout.fillWidth: true
                Layout.leftMargin: 14
                Layout.rightMargin: 14
                Layout.minimumHeight: 70
                spacing: 12
                Button {
                    visible: window.ui.shows.Back
                    Layout.minimumWidth: 132
                    name: "Back"
                    label: "Back"
                    badge: window.ui.typing ? "" : "B"
                }
                ColumnLayout {
                    spacing: 0
                    Label {
                        text: window.ui.title
                        font { pixelSize: 22; bold: true }
                        horizontalAlignment: Text.AlignHCenter
                        wrapMode: Text.NoWrap
                        elide: Text.ElideRight
                        Accessible.role: Accessible.Heading
                    }
                    Label { text: window.ui.progress; color: Look.dim; horizontalAlignment: Text.AlignHCenter }
                }
                Button {
                    visible: window.ui.shows.Keyboard
                    Layout.minimumWidth: 132
                    name: "Keyboard"
                    label: "Keyboard"
                    badge: window.ui.typing ? "B" : ""
                    color: window.ui.typing ? Look.chosen : Look.button
                }
                Button {
                    visible: window.ui.shows.Next
                    Layout.minimumWidth: 132
                    name: "Next"
                    label: "Next"
                    look: "main"
                    badge: "menu"
                }
                Button {
                    visible: window.ui.shows.Power
                    implicitHeight: 54
                    radius: 16
                    textSize: 20
                    name: "Power"
                    label: "Power"
                    icon: "power"
                }
            }
            Loader {
                id: pages
                property string name: window.ui.page
                Layout.fillWidth: true
                Layout.fillHeight: true
                sourceComponent: one
                // A new one for every page, so it starts at the top.
                onNameChanged: {
                    sourceComponent = null
                    sourceComponent = one
                }
                Component { id: one; Page { name: pages.name } }
            }
            Label {
                Layout.leftMargin: 14
                Layout.minimumHeight: 62
                verticalAlignment: Text.AlignVCenter
                text: window.ui.battery
                color: Look.dim
            }
        }
        Keyboard {
            id: keyboard
            width: parent.width
            height: Math.round(window.height * 200 / 540)
            // Not y, or it would also slide when the window changes its size, as it does when it opens.
            property real open: window.ui.typing ? 1 : 0
            Behavior on open { NumberAnimation { duration: 120; easing.type: Easing.OutQuad } }
            y: parent.height - open * height
            visible: open > 0
        }
        Loader {
            anchors.fill: parent
            active: window.ui.power
            sourceComponent: Power {}
        }
    }
}
