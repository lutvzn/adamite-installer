//! Pictures as SVG paths, for interfaces without GTK, which brings its own. They're lines 2 wide with
//! round ends, on a square of 24.

pub const ALL: [(&str, &str); 16] = [
    ("check", "M5 13l4 4L19 7"),
    ("warning", "M12 4L2.5 20h19zM12 10v4M12 17v0.2"),
    ("power", "M12 3v9M6.5 6.5a8 8 0 1 0 11 0"),
    ("restart", "M20 12a8 8 0 1 1-2.5-5.8M20 3v4.5h-4.5"),
    ("moon", "M20 14.5A8.5 8.5 0 1 1 9.5 4a7 7 0 0 0 10.5 10.5z"),
    ("lock", "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3"),
    ("shift", "M12 4l8 9h-4.5v6h-7v-6H4z"),
    ("shift-lock", "M12 3l8 8h-4.5v5h-7v-5H4zM8.5 20h7"),
    ("backspace", "M9 5h12v14H9l-7-7zM12 9.5l5 5M17 9.5l-5 5"),
    ("enter", "M20 6v6H5M9 8l-4 4 4 4"),
    (
        "online",
        "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zM3 12h18M12 3c3 3 3 15 0 18M12 3c-3 3-3 15 0 18",
    ),
    ("menu", "M4 7h16M4 12h16M4 17h16"),
    ("wifi-0", "M12 19v0.2"),
    ("wifi-1", "M12 19v0.2M9 16a4.2 4.2 0 0 1 6 0"),
    (
        "wifi-2",
        "M12 19v0.2M9 16a4.2 4.2 0 0 1 6 0M6 13a8.5 8.5 0 0 1 12 0",
    ),
    (
        "wifi-3",
        "M12 19v0.2M9 16a4.2 4.2 0 0 1 6 0M6 13a8.5 8.5 0 0 1 12 0M3 10a12.7 12.7 0 0 1 18 0",
    ),
];
