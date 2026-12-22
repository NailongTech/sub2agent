//! A small, compile-time Shades pixel mascot for the one-shot welcome screen.

pub const FRAMES: [[&str; 12]; 4] = [
    [
        "                 ",
        "       oooo      ",
        "       oWPo      ",
        "       oPPo      ",
        "   ooooPPPooo    ",
        "  oWWPPPPPWWo    ",
        " oWWPPPPPWWWo    ",
        " oWWKKKKKKWWWo    ",
        " oWWKKKKKKWWWo    ",
        " oWWWWWWWWWWo    ",
        "  oWWWWWWWWo     ",
        "    oooooo       ",
    ],
    [
        "                 ",
        "       oooo      ",
        "       oWPo      ",
        "       oPPo      ",
        "   ooooPPPooo    ",
        "  oWWPPPPPWWo    ",
        " oWWPPPPoWWWo    ",
        " oWWKTTKTTWWWo    ",
        " oWWKKKKKKWWWo    ",
        " oWWWWWWWWWWo    ",
        "  oWWWWWWWWo     ",
        "    oooooo       ",
    ],
    [
        "       oooo      ",
        "       oWPo      ",
        "       oPPo      ",
        "   ooooPPPooo    ",
        "  oWWPPPPPWWo    ",
        " oWWPPPPPWWWo    ",
        " oWWPoPPPWWWo    ",
        " oWWKKKKKKWWWo    ",
        " oWWKKKKKKWWWo    ",
        " oWWWWWWWWWWo    ",
        "  oWWWWWWWWo     ",
        "    oooooo       ",
    ],
    [
        "       oooo      ",
        "       oWPo      ",
        "       oPPo      ",
        "   ooooPPPooo    ",
        "  oWWPPPPPWWo    ",
        " oWWPPPPPWWWo    ",
        " oWWKKKKKKWWo     ",
        " oWWKKKKKKWWo     ",
        " oWWKTTKTTWWWo    ",
        " oWWWWWWWWWWo    ",
        "  oWWWWWWWWo     ",
        "    oooooo       ",
    ],
];

pub fn mascot(frame: usize) -> [&'static str; 12] {
    match frame % FRAMES.len() {
        0 => FRAMES[0],
        1 => FRAMES[1],
        2 => FRAMES[2],
        _ => FRAMES[3],
    }
}
