import QtQuick
import QtQuick.Shapes
import adamite

Item {
    id: icon
    property string name
    property real size: 24
    property color color: Look.text
    implicitWidth: size
    implicitHeight: size
    Shape {
        width: 24
        height: 24
        scale: icon.size / 24
        transformOrigin: Item.TopLeft
        preferredRendererType: Shape.CurveRenderer
        ShapePath {
            strokeColor: icon.color
            strokeWidth: 2
            fillColor: "transparent"
            capStyle: ShapePath.RoundCap
            joinStyle: ShapePath.RoundJoin
            PathSvg { path: Look.fixed.icons[icon.name] ?? "" }
        }
    }
}
