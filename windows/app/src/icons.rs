//! The Android app's 24×24 line icons (ui/Icons.kt, from the web app): the same SVG paths, parsed and flattened
//! once into polylines, drawn as strokes (round caps) or filled (ear-clipped, so concave shapes fill right).

use std::collections::HashMap;
use std::sync::OnceLock;

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Check, Close, Back, Live, Joystick, Replay, History, Refresh, Camera, Sound, Mute, Up, Down, Left, Right, Home,
    Minus, Plus, Expand, Collapse, Moon, Settings, Play, PrevClip, NextClip, FastForward, Edit, Pause, Calendar, Lock,
    Base, Plug, Person, Vehicle, Pet, Motion, Wifi, Cell, Globe, Bell, Cams, Eye, EyeOff, Mail, Search, Key, Power,
    Target, Grid, Record, Download, Trash, More, Folder, Star, StarFill, Unlock, Panel, Walk, WalkOff,
    // Settings rows and section titles (the shared catalogue: same paths in all three apps).
    BellOff, Pip, Stop, Sliders, Route, Rotate, Info, Logout, Stats, Bookmark, Save, Resolution, Lens, Repeat, Gauge, Track, Linkage, Wrench, Doorbell, Package, Mic, Face, Timer, Hourglass, Clock, Bulb, Filter, Pulse, Link, Network, Chip, List, Drive, Keyboard, Battery, Bluetooth, Tag, Shield, Cloud, Alert, Zone,
}

struct Sub {
    pts: Vec<Pos2>,
    closed: bool,
}

struct Part {
    subs: Vec<Sub>,
    filled: bool,
    width: f32,
}

fn def(i: Icon) -> (&'static [&'static str], &'static [usize], f32) {
    use Icon::*;
    match i {
        Check => (&["M5 12.5l4.5 4.5L19 7.5"], &[], 2.0),
        Close => (&["M6 6l12 12M18 6L6 18"], &[], 2.0),
        Back => (&["M15 5l-7 7 7 7"], &[], 2.0),
        Live => (&["M12 9.4a2.6 2.6 0 1 0 0 5.2a2.6 2.6 0 1 0 0 -5.2z", "M8.2 8.2a5.4 5.4 0 0 0 0 7.6M15.8 8.2a5.4 5.4 0 0 1 0 7.6M5.3 5.3a9.5 9.5 0 0 0 0 13.4M18.7 5.3a9.5 9.5 0 0 1 0 13.4"], &[0], 2.0),
        Joystick => (&["M12 3v18M3 12h18", "M9 6l3-3 3 3M9 18l3 3 3-3M6 9l-3 3 3 3M18 9l3 3-3 3"], &[], 2.0),
        Replay => (&["M3.5 12a8.5 8.5 0 1 0 2.5-6", "M3.5 4.5v4.5H8"], &[], 2.0),
        History => (&["M3.5 12a8.5 8.5 0 1 0 2.5-6", "M3.5 4.5v4.5H8", "M12 7.5V12l3 2"], &[], 2.0),
        Refresh => (&["M20 12a8 8 0 1 1-2.4-5.7", "M20 4.5v4.5h-4.5"], &[], 2.0),
        Camera => (&["M4 8.5A1.5 1.5 0 0 1 5.5 7h2.2L9.2 5h5.6l1.5 2h2.2A1.5 1.5 0 0 1 20 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z", "M12 9.6a3.4 3.4 0 1 0 0 6.8a3.4 3.4 0 1 0 0 -6.8z"], &[], 2.0),
        Sound => (&["M4 9.5h3.5L12 5.5v13l-4.5-4H4z", "M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11"], &[0], 2.0),
        Mute => (&["M4 9.5h3.5L12 5.5v13l-4.5-4H4z", "M16 9.5l5 5M21 9.5l-5 5"], &[0], 2.0),
        Up => (&["M6 14.5l6-6 6 6"], &[], 2.0),
        Down => (&["M6 9.5l6 6 6-6"], &[], 2.0),
        Left => (&["M14.5 6l-6 6 6 6"], &[], 2.0),
        Right => (&["M9.5 6l6 6-6 6"], &[], 2.0),
        Home => (&["M4 11l8-7 8 7", "M6.5 9.5V20h4v-5h3v5h4V9.5"], &[], 2.0),
        Minus => (&["M5 12h14"], &[], 2.0),
        Plus => (&["M12 5v14M5 12h14"], &[], 2.0),
        Expand => (&["M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5"], &[], 2.0),
        Collapse => (&["M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5"], &[], 2.0),
        Moon => (&["M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z"], &[], 2.0),
        Settings => (&["M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0 -6z", "M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"], &[], 1.8),
        Play => (&["M8 5.5v13a1 1 0 0 0 1.5.86l10.4-6.5a1 1 0 0 0 0-1.72L9.5 4.64A1 1 0 0 0 8 5.5z"], &[0], 2.0),
        PrevClip => (&["M6.5 5.5v13", "M18 6.3v11.4a.8.8 0 0 1-1.2.7L9.6 12.7a.8.8 0 0 1 0-1.4l7.2-5.7a.8.8 0 0 1 1.2.7z"], &[1], 2.0),
        NextClip => (&["M17.5 5.5v13", "M6 6.3v11.4a.8.8 0 0 0 1.2.7l7.2-5.7a.8.8 0 0 0 0-1.4L7.2 5.6A.8.8 0 0 0 6 6.3z"], &[1], 2.0),
        FastForward => (&["M3.5 6.6v10.8a.7.7 0 0 0 1.1.6L12 12.6a.7.7 0 0 0 0-1.2L4.6 6A.7.7 0 0 0 3.5 6.6z", "M12 6.6v10.8a.7.7 0 0 0 1.1.6l7.4-5.4a.7.7 0 0 0 0-1.2L13.1 6a.7.7 0 0 0-1.1.6z"], &[0, 1], 2.0),
        Edit => (&["M4.5 19.5h3.8L18.6 9.2a1.9 1.9 0 0 0 0-2.7l-1.1-1.1a1.9 1.9 0 0 0-2.7 0L4.5 15.7z", "M13.5 7l3.5 3.5"], &[], 2.0),
        Pause => (&["M6.5 5h4v14h-4zM13.5 5h4v14h-4z"], &[0], 2.0),
        Calendar => (&["M6.5 5.5h11A2.5 2.5 0 0 1 20 8v9.5a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 17.5V8a2.5 2.5 0 0 1 2.5-2.5z", "M4 10h16M8.5 3.5v4M15.5 3.5v4"], &[], 2.0),
        Lock => (&["M7.5 10.5h9A2.5 2.5 0 0 1 19 13v5a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 5 18v-5a2.5 2.5 0 0 1 2.5-2.5z", "M8 10.5V8a4 4 0 0 1 8 0v2.5M12 14.5v2"], &[], 2.0),
        Base => (&["M6.5 12h11a2.5 2.5 0 0 1 2.5 2.5v2.5a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 17v-2.5A2.5 2.5 0 0 1 6.5 12z", "M8 15.8h.01M12 15.8h.01M8.5 8.5a5 5 0 0 1 7 0M6 6a8.5 8.5 0 0 1 12 0"], &[], 2.0),
        Plug => (&["M9 3v5M15 3v5M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0zM12 17v4"], &[], 2.0),
        Person => (&["M12 3.8a3.2 3.2 0 1 0 0 6.4a3.2 3.2 0 1 0 0 -6.4z", "M5.5 20a6.5 6.5 0 0 1 13 0"], &[], 2.0),
        Vehicle => (&["M5 16.8H3.5v-3.4c0-.8.5-1.5 1.3-1.7l2-.6 2.4-3.4c.4-.5 1-.8 1.6-.8h4.6c.6 0 1.2.3 1.6.8l2.7 3.4 1.5.4c.8.2 1.3.9 1.3 1.7v3.6H19M9 16.8h6M9 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M19 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M8.4 11.2h10.4M13.2 7.3v3.9"], &[], 2.0),
        Pet => (&["M5 9.5L6 3.8l4.2 3.1a8 8 0 0 1 3.6 0L18 3.8l1 5.7c.7 1.1 1 2.4 1 3.7 0 4.2-3.6 6.8-8 6.8s-8-2.6-8-6.8c0-1.3.3-2.6 1-3.7zM9.2 13.2h.01M14.8 13.2h.01"], &[], 2.0),
        Motion => (&["M4.5 19.5c-.5-7.6 4.2-13.4 13-14.5.6 8.6-4.8 14-13 14.5zM4.5 19.5l8-8M16 17h4M18 20.5h2.5"], &[], 2.0),
        Wifi => (&["M2.5 9a14 14 0 0 1 19 0", "M5.5 12.3a9.5 9.5 0 0 1 13 0", "M8.6 15.6a5 5 0 0 1 6.8 0", "M12 19.2h.01"], &[], 2.0),
        Cell => (&["M5 19v-3", "M9.5 19v-6", "M14 19V9.5", "M18.5 19V5.5"], &[], 2.0),
        Globe => (&["M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0 -17z", "M3.5 12h17", "M12 3.5c2.4 2.3 3.6 5.1 3.6 8.5s-1.2 6.2-3.6 8.5c-2.4-2.3-3.6-5.1-3.6-8.5s1.2-6.2 3.6-8.5z"], &[], 2.0),
        Bell => (&["M6.5 16.5V11a5.5 5.5 0 0 1 11 0v5.5l1.5 1.8h-14z", "M10 20.8h4"], &[], 2.0),
        Cams => (&["M3.5 7.5A1.5 1.5 0 0 1 5 6h9.5A1.5 1.5 0 0 1 16 7.5v9a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5z", "M16 10.5l4.5-2.5v8l-4.5-2.5"], &[], 2.0),
        Eye => (&["M2.5 12s3.5-6.5 9.5-6.5S21.5 12 21.5 12s-3.5 6.5-9.5 6.5S2.5 12 2.5 12z", "M12 9.2a2.8 2.8 0 1 0 0 5.6a2.8 2.8 0 1 0 0 -5.6z"], &[], 2.0),
        EyeOff => (&["M3.5 3.5l17 17", "M10.4 5.6A9.7 9.7 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a16.8 16.8 0 0 1-2.7 3.5", "M6.7 6.7C4 8.4 2.5 12 2.5 12s3.5 6.5 9.5 6.5c1.7 0 3.2-.5 4.5-1.2", "M10 10a2.8 2.8 0 0 0 4 4"], &[], 2.0),
        Mail => (&["M5 5.5h14A1.5 1.5 0 0 1 20.5 7v10a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 17V7A1.5 1.5 0 0 1 5 5.5z", "M4 7l8 6 8-6"], &[], 2.0),
        Search => (&["M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0 -13z", "M15.5 15.5L20 20"], &[], 2.0),
        Key => (&["M7.5 8.5a3.5 3.5 0 1 0 0 7a3.5 3.5 0 1 0 0 -7z", "M11 12h9.5M17.5 12v3M20.5 12v2.5"], &[], 2.0),
        Power => (&["M12 3.5v8", "M7.2 6.6a7.5 7.5 0 1 0 9.6 0"], &[], 2.4),
        Target => (&["M12 5a7 7 0 1 0 0 14a7 7 0 1 0 0 -14z", "M12 9.8a2.2 2.2 0 1 0 0 4.4a2.2 2.2 0 1 0 0 -4.4z", "M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3"], &[], 2.0),
        Panel => (&["M5 4.5h14A1.5 1.5 0 0 1 20.5 6v12a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 18V6A1.5 1.5 0 0 1 5 4.5z", "M14.5 4.5v15"], &[], 2.0),
        Grid => (&["M4.5 4.5h6v6h-6zM13.5 4.5h6v6h-6zM4.5 13.5h6v6h-6zM13.5 13.5h6v6h-6z"], &[], 2.0),
        Record => (&["M12 6.5a5.5 5.5 0 1 0 0 11a5.5 5.5 0 1 0 0 -11z"], &[0], 2.0),
        Download => (&["M12 4v11", "M7.5 10.5L12 15l4.5-4.5", "M5 19.5h14"], &[], 2.0),
        Trash => (&["M4.5 7h15", "M9.5 7V4.5h5V7", "M6.5 7l1 12.5h9l1-12.5", "M10 11v5M14 11v5"], &[], 2.0),
        More => (&["M6 12h.01M12 12h.01M18 12h.01"], &[], 3.2),
        Folder => (&["M3.5 7A1.5 1.5 0 0 1 5 5.5h4.2l2 2.2H19A1.5 1.5 0 0 1 20.5 9.2v8.3A1.5 1.5 0 0 1 19 19H5a1.5 1.5 0 0 1-1.5-1.5z"], &[], 2.0),
        Star => (&["M12 3.8l2.5 5.1 5.6.8-4.05 3.95.95 5.6L12 16.6l-5 2.65.95-5.6L3.9 9.7l5.6-.8z"], &[], 1.8),
        StarFill => (&["M12 3.8l2.5 5.1 5.6.8-4.05 3.95.95 5.6L12 16.6l-5 2.65.95-5.6L3.9 9.7l5.6-.8z"], &[0], 1.8),
        // A walking figure (the home card's motion-detection switch); struck through while detection is off.
        Walk => (&["M13.5 2.6a1.9 1.9 0 1 0 0 3.8a1.9 1.9 0 1 0 0-3.8z", "M12.3 8.4L10.4 14l3.1 2.6V21", "M10.4 14L8 21", "M7.2 11.6l3-3h3.2l2 3.1 2.6 1"], &[0], 2.0),
        WalkOff => (&["M13.5 2.6a1.9 1.9 0 1 0 0 3.8a1.9 1.9 0 1 0 0-3.8z", "M12.3 8.4L10.4 14l3.1 2.6V21", "M10.4 14L8 21", "M7.2 11.6l3-3h3.2l2 3.1 2.6 1", "M4 4l16 16"], &[0], 2.0),
        Unlock => (&["M7.5 10.5h9A2.5 2.5 0 0 1 19 13v5a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 5 18v-5a2.5 2.5 0 0 1 2.5-2.5z", "M8 10.5V8a4 4 0 0 1 7.75-1.4M12 14.5v2"], &[], 2.0),
        // The settings catalogue (Android's Icons.kt / IcX, the web's util.js `I`).
        BellOff => (&["M6.5 16.5V11a5.5 5.5 0 0 1 11 0v5.5l1.5 1.8h-14z", "M10 20.8h4", "M4 4l16 16"], &[], 2.0),
        Pip => (&["M4.5 5.5h15A1.5 1.5 0 0 1 21 7v10a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17V7a1.5 1.5 0 0 1 1.5-1.5z", "M12.5 12h5.5v4h-5.5z"], &[1], 2.0),
        Stop => (&["M7 7h10v10H7z"], &[0], 2.0),
        Sliders => (&["M4 7h9M17 7h3M4 17h3M11 17h9", "M15 5v4M9 15v4"], &[], 2.0),
        Route => (&["M6 18.5a2 2 0 1 0 0-4a2 2 0 1 0 0 4zM18 9.5a2 2 0 1 0 0-4a2 2 0 1 0 0 4z", "M8 16.5h7.5a2.5 2.5 0 0 0 0-5h-7a2.5 2.5 0 0 1 0-5H16"], &[], 2.0),
        Rotate => (&["M20 12a8 8 0 1 1-2.4-5.7", "M20 4.5v4.5h-4.5", "M12 9.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0 -5z"], &[], 2.0),
        Info => (&["M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0 -17z", "M12 11v5.5M12 7.8h.01"], &[], 2.0),
        Logout => (&["M10 4H6.5A2.5 2.5 0 0 0 4 6.5v11A2.5 2.5 0 0 0 6.5 20H10", "M15 16l4-4-4-4M19 12H9"], &[], 2.0),
        Stats => (&["M4 19.5h16", "M7 16v-4M11 16V8M15 16v-6M19 16V5"], &[], 2.0),
        Bookmark => (&["M6.5 4h11v16l-5.5-4-5.5 4z"], &[], 2.0),
        // A floppy disk.
        Save => (&["M6 4h10.5L20 7.5V18a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z", "M8 4v4.5h7V4", "M7.5 20v-5.5h9V20"], &[], 2.0),
        Resolution => (&["M5 5.5h14a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2z", "M7 9.5v5M7 12h3.5M10.5 9.5v5", "M13.5 9.5v5H15a2.5 2.5 0 0 0 0-5z"], &[], 1.8),
        Lens => (&["M8.5 2.5h7A2.5 2.5 0 0 1 18 5v14a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 6 19V5a2.5 2.5 0 0 1 2.5-2.5z", "M12 5.2a2.8 2.8 0 1 0 0 5.6a2.8 2.8 0 1 0 0-5.6z", "M12 13.2a2.8 2.8 0 1 0 0 5.6a2.8 2.8 0 1 0 0-5.6z"], &[], 2.0),
        Repeat => (&["M17 2.5l3 3-3 3", "M4 11.5V10a4.5 4.5 0 0 1 4.5-4.5H20", "M7 21.5l-3-3 3-3", "M20 12.5V14a4.5 4.5 0 0 1-4.5 4.5H4"], &[], 2.0),
        Gauge => (&["M4.2 17.5a8.5 8.5 0 1 1 15.6 0", "M12 14l3.8-4", "M12 12.4a1.6 1.6 0 1 0 0 3.2a1.6 1.6 0 1 0 0-3.2z"], &[2], 2.0),
        Track => (&["M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16", "M12 7.3a2 2 0 1 0 0 4a2 2 0 1 0 0-4z", "M8.5 16.5a3.5 3.5 0 0 1 7 0"], &[], 2.0),
        Linkage => (&["M5.5 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z", "M18.5 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z", "M9.5 12H14M11.8 9.8l2.2 2.2-2.2 2.2"], &[], 2.0),
        Wrench => (&["M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"], &[], 2.0),
        Doorbell => (&["M9.5 2.5h5A2.5 2.5 0 0 1 17 5v14a2.5 2.5 0 0 1-2.5 2.5h-5A2.5 2.5 0 0 1 7 19V5a2.5 2.5 0 0 1 2.5-2.5z", "M12 6.8h.01", "M12 12.2a2.6 2.6 0 1 0 0 5.2a2.6 2.6 0 1 0 0-5.2z"], &[], 2.0),
        Package => (&["M12 3l8 4.5v9L12 21l-8-4.5v-9z", "M4 7.5l8 4.5 8-4.5", "M12 12v9", "M8 5.25l8 4.5"], &[], 2.0),
        Mic => (&["M12 3.5a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0v-5a3 3 0 0 0-3-3z", "M5.5 11a6.5 6.5 0 0 0 13 0", "M12 17.5v3"], &[], 2.0),
        Face => (&["M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17z", "M9 10h.01M15 10h.01", "M8.5 14.5a4.5 4.5 0 0 0 7 0"], &[], 2.0),
        Timer => (&["M12 6.5a7 7 0 1 0 0 14a7 7 0 1 0 0-14z", "M10 2.5h4M12 2.5v4", "M12 13.5l2.5-2.5"], &[], 2.0),
        Hourglass => (&["M6.5 3.5h11M6.5 20.5h11", "M8 3.5v2.8a4 4 0 0 0 1.6 3.2L12 11.5l2.4-2a4 4 0 0 0 1.6-3.2V3.5", "M8 20.5v-2.8a4 4 0 0 1 1.6-3.2L12 12.5l2.4 2a4 4 0 0 1 1.6 3.2v2.8"], &[], 2.0),
        Clock => (&["M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17z", "M12 7.5V12l3 2"], &[], 2.0),
        Bulb => (&["M12 3a6 6 0 0 0-3.5 10.9c.6.5 1 1.2 1 2v.6h5v-.6c0-.8.4-1.5 1-2A6 6 0 0 0 12 3z", "M9.5 19h5M10.5 21.5h3"], &[], 2.0),
        Filter => (&["M4 5h16l-6.2 7.4V18l-3.6 2v-7.6z"], &[], 2.0),
        Pulse => (&["M3 12h4l2.5-6.5 5 13 2.5-6.5h4"], &[], 2.0),
        Link => (&["M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71", "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"], &[], 2.0),
        Network => (&["M9.5 3.5h5v4h-5z", "M3.5 16.5h5v4h-5zM15.5 16.5h5v4h-5z", "M12 7.5V12M6 16.5V12h12v4.5"], &[], 2.0),
        Chip => (&["M7.5 6h9A1.5 1.5 0 0 1 18 7.5v9a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 6 16.5v-9A1.5 1.5 0 0 1 7.5 6z", "M10 10h4v4h-4z", "M9.5 3v3M14.5 3v3M9.5 18v3M14.5 18v3M3 9.5h3M3 14.5h3M18 9.5h3M18 14.5h3"], &[], 2.0),
        List => (&["M9 6h11M9 12h11M9 18h11", "M4.5 6h.01M4.5 12h.01M4.5 18h.01"], &[], 2.0),
        Drive => (&["M3.5 13.5L6.3 5.4A1.5 1.5 0 0 1 7.7 4.5h8.6a1.5 1.5 0 0 1 1.4.9l2.8 8.1v5a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5z", "M3.5 13.5h17", "M7 16.8h.01M10 16.8h.01"], &[], 2.0),
        Keyboard => (&["M4.5 6h15A1.5 1.5 0 0 1 21 7.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 16.5v-9A1.5 1.5 0 0 1 4.5 6z", "M7 10h.01M10 10h.01M13 10h.01M16 10h.01", "M8 14h8"], &[], 2.0),
        Battery => (&["M4.5 7.5h13A1.5 1.5 0 0 1 19 9v6a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 3 15V9a1.5 1.5 0 0 1 1.5-1.5z", "M21.5 10.5v3"], &[], 2.0),
        Bluetooth => (&["M7 7l10 10-5 4.5V2.5L17 7 7 17"], &[], 2.0),
        Tag => (&["M3.5 12.1V4.5a1 1 0 0 1 1-1h7.6a1 1 0 0 1 .7.3l8 8a1 1 0 0 1 0 1.4l-7.6 7.6a1 1 0 0 1-1.4 0l-8-8a1 1 0 0 1-.3-.7z", "M8 8h.01"], &[], 2.0),
        Shield => (&["M12 3l7.5 3v5.5c0 4.5-3.2 8.2-7.5 9.5-4.3-1.3-7.5-5-7.5-9.5V6z"], &[], 2.0),
        Cloud => (&["M7 18.5h10.5A4 4 0 0 0 18.1 10.55A6 6 0 0 0 6.6 9.1A4.75 4.75 0 0 0 7 18.5z"], &[], 2.0),
        Alert => (&["M10.3 4.2L2.8 17.5A2 2 0 0 0 4.5 20.5h15a2 2 0 0 0 1.7-3L13.7 4.2a2 2 0 0 0-3.4 0z", "M12 9.5V14M12 17.2h.01"], &[], 2.0),
        // A hexagon with a dot: activity zones.
        Zone => (&["M12 3.5l7.4 4.25v8.5L12 20.5l-7.4-4.25v-8.5z", "M12 10.6a1.4 1.4 0 1 0 0 2.8a1.4 1.4 0 1 0 0 -2.8z"], &[1], 2.0),
    }
}

pub fn event_icon(t: &str) -> Icon {
    match t {
        "person" => Icon::Person,
        "vehicle" => Icon::Vehicle,
        "pet" => Icon::Pet,
        _ => Icon::Motion,
    }
}

fn cache() -> &'static std::sync::Mutex<HashMap<Icon, &'static [Part]>> {
    static C: OnceLock<std::sync::Mutex<HashMap<Icon, &'static [Part]>>> = OnceLock::new();
    C.get_or_init(Default::default)
}

fn parts(i: Icon) -> &'static [Part] {
    let mut c = cache().lock().unwrap();
    if let Some(p) = c.get(&i) {
        return p;
    }
    let (paths, filled, width) = def(i);
    let v: Vec<Part> = paths.iter().enumerate().map(|(k, d)| Part { subs: parse(d), filled: filled.contains(&k), width }).collect();
    let leaked: &'static [Part] = Box::leak(v.into_boxed_slice());
    c.insert(i, leaked);
    leaked
}

/// Draw `icon` fitted into `rect` (square-ish) in `color`.
pub fn paint(p: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let s = rect.width().min(rect.height()) / 24.0;
    let o = rect.center() - egui::vec2(12.0 * s, 12.0 * s);
    let map = |q: Pos2| Pos2::new(o.x + q.x * s, o.y + q.y * s);
    for part in parts(icon) {
        if part.filled {
            for sub in &part.subs {
                let pts: Vec<Pos2> = sub.pts.iter().map(|q| map(*q)).collect();
                fill(p, &pts, color);
            }
        } else {
            let w = (part.width * s).max(1.0);
            for sub in &part.subs {
                let pts: Vec<Pos2> = sub.pts.iter().map(|q| map(*q)).collect();
                if pts.len() < 2 {
                    continue;
                }
                // A dot ("h.01"): a round point.
                let len: f32 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
                if len < 0.3 * s {
                    p.circle_filled(pts[0], w / 2.0, color);
                    continue;
                }
                if sub.closed {
                    p.add(Shape::closed_line(pts, Stroke::new(w, color)));
                } else {
                    let (a, b) = (pts[0], *pts.last().unwrap());
                    p.add(Shape::line(pts, Stroke::new(w, color)));
                    // Round caps.
                    p.circle_filled(a, w / 2.0, color);
                    p.circle_filled(b, w / 2.0, color);
                }
            }
        }
    }
}

/// Paint at `center` with the given side length.
pub fn paint_at(p: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    paint(p, icon, Rect::from_center_size(center, egui::vec2(size, size)), color)
}

fn fill(p: &Painter, pts: &[Pos2], color: Color32) {
    let mut poly: Vec<Pos2> = pts.to_vec();
    if poly.len() > 2 && poly[0].distance(*poly.last().unwrap()) < 0.01 {
        poly.pop();
    }
    if poly.len() < 3 {
        return;
    }
    let tris = ear_clip(&poly);
    let mut mesh = Mesh::default();
    for q in &poly {
        mesh.vertices.push(Vertex { pos: *q, uv: WHITE_UV, color });
    }
    for t in tris {
        mesh.indices.extend_from_slice(&[t[0] as u32, t[1] as u32, t[2] as u32]);
    }
    p.add(Shape::mesh(mesh));
    // A thin outline anti-aliases the edge.
    p.add(Shape::closed_line(poly, Stroke::new(0.8, color)));
}

fn ear_clip(poly: &[Pos2]) -> Vec<[usize; 3]> {
    let n = poly.len();
    let area: f32 = (0..n).map(|i| { let (a, b) = (poly[i], poly[(i + 1) % n]); a.x * b.y - b.x * a.y }).sum();
    let ccw = area > 0.0;
    let mut idx: Vec<usize> = (0..n).collect();
    let mut out = Vec::new();
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let mut guard = 0;
    while idx.len() > 3 && guard < 10_000 {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            let (ia, ib, ic) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            let (a, b, c) = (poly[ia], poly[ib], poly[ic]);
            let cr = cross(a, b, c);
            if (cr > 0.0) != ccw || cr.abs() < 1e-6 {
                continue;
            }
            let inside = idx.iter().any(|&j| {
                if j == ia || j == ib || j == ic {
                    return false;
                }
                let q = poly[j];
                let (d1, d2, d3) = (cross(a, b, q), cross(b, c, q), cross(c, a, q));
                if ccw { d1 > 0.0 && d2 > 0.0 && d3 > 0.0 } else { d1 < 0.0 && d2 < 0.0 && d3 < 0.0 }
            });
            if inside {
                continue;
            }
            out.push([ia, ib, ic]);
            idx.remove(k);
            clipped = true;
            break;
        }
        if !clipped {
            break;
        }
    }
    if idx.len() >= 3 {
        for k in 1..idx.len() - 1 {
            out.push([idx[0], idx[k], idx[k + 1]]);
        }
    }
    out
}

// ---- SVG path parsing --------------------------------------------------------------------------------------

struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl Lexer<'_> {
    fn skip(&mut self) {
        while self.i < self.s.len() && (self.s[self.i] == b' ' || self.s[self.i] == b',' || self.s[self.i] == b'\n') {
            self.i += 1;
        }
    }
    fn cmd(&mut self) -> Option<u8> {
        self.skip();
        let c = *self.s.get(self.i)?;
        if c.is_ascii_alphabetic() {
            self.i += 1;
            Some(c)
        } else {
            None
        }
    }
    fn has_num(&mut self) -> bool {
        self.skip();
        self.s.get(self.i).map(|c| c.is_ascii_digit() || *c == b'-' || *c == b'.' || *c == b'+').unwrap_or(false)
    }
    fn num(&mut self) -> f32 {
        self.skip();
        let st = self.i;
        if self.i < self.s.len() && (self.s[self.i] == b'-' || self.s[self.i] == b'+') {
            self.i += 1;
        }
        let mut dot = false;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c.is_ascii_digit() {
                self.i += 1;
            } else if c == b'.' && !dot {
                dot = true;
                self.i += 1;
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.s[st..self.i]).ok().and_then(|t| t.parse().ok()).unwrap_or(0.0)
    }
    fn flag(&mut self) -> bool {
        self.skip();
        let c = self.s.get(self.i).copied().unwrap_or(b'0');
        self.i += 1;
        c == b'1'
    }
}

fn parse(d: &str) -> Vec<Sub> {
    let mut lx = Lexer { s: d.as_bytes(), i: 0 };
    let mut subs: Vec<Sub> = Vec::new();
    let mut cur: Vec<Pos2> = Vec::new();
    let mut p = Pos2::ZERO;
    let mut start = Pos2::ZERO;
    let mut last_ctrl: Option<Pos2> = None;
    let mut cmd = b'M';
    let flush = |cur: &mut Vec<Pos2>, subs: &mut Vec<Sub>, closed: bool| {
        if cur.len() >= 2 {
            subs.push(Sub { pts: std::mem::take(cur), closed });
        } else {
            cur.clear();
        }
    };
    loop {
        if let Some(c) = lx.cmd() {
            cmd = c;
        } else if !lx.has_num() {
            break;
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { p } else { Pos2::ZERO };
        match cmd.to_ascii_uppercase() {
            b'M' => {
                flush(&mut cur, &mut subs, false);
                let (x, y) = (lx.num(), lx.num());
                p = Pos2::new(base.x + x, base.y + y);
                start = p;
                cur.push(p);
                last_ctrl = None;
                cmd = if rel { b'l' } else { b'L' };
            }
            b'L' => {
                let (x, y) = (lx.num(), lx.num());
                p = Pos2::new(base.x + x, base.y + y);
                cur.push(p);
                last_ctrl = None;
            }
            b'H' => {
                let x = lx.num();
                p = Pos2::new(if rel { p.x + x } else { x }, p.y);
                cur.push(p);
                last_ctrl = None;
            }
            b'V' => {
                let y = lx.num();
                p = Pos2::new(p.x, if rel { p.y + y } else { y });
                cur.push(p);
                last_ctrl = None;
            }
            b'C' | b'S' => {
                let c1 = if cmd.to_ascii_uppercase() == b'C' {
                    let (x, y) = (lx.num(), lx.num());
                    Pos2::new(base.x + x, base.y + y)
                } else {
                    last_ctrl.map(|c| Pos2::new(2.0 * p.x - c.x, 2.0 * p.y - c.y)).unwrap_or(p)
                };
                let (x2, y2) = (lx.num(), lx.num());
                let c2 = Pos2::new(base.x + x2, base.y + y2);
                let (x, y) = (lx.num(), lx.num());
                let e = Pos2::new(base.x + x, base.y + y);
                for k in 1..=10 {
                    let t = k as f32 / 10.0;
                    let u = 1.0 - t;
                    let q = Pos2::new(
                        u * u * u * p.x + 3.0 * u * u * t * c1.x + 3.0 * u * t * t * c2.x + t * t * t * e.x,
                        u * u * u * p.y + 3.0 * u * u * t * c1.y + 3.0 * u * t * t * c2.y + t * t * t * e.y,
                    );
                    cur.push(q);
                }
                last_ctrl = Some(c2);
                p = e;
            }
            b'A' => {
                let (rx, ry, rot, large, sweep) = (lx.num(), lx.num(), lx.num(), lx.flag(), lx.flag());
                let (x, y) = (lx.num(), lx.num());
                let e = Pos2::new(base.x + x, base.y + y);
                arc(&mut cur, p, e, rx, ry, rot, large, sweep);
                p = e;
                last_ctrl = None;
            }
            b'Z' => {
                if let Some(f) = cur.first().copied() {
                    if cur.last().map(|l| l.distance(f) > 0.001).unwrap_or(false) {
                        cur.push(f);
                    }
                }
                flush(&mut cur, &mut subs, true);
                p = start;
                cur.push(p);
                last_ctrl = None;
            }
            _ => break,
        }
    }
    flush(&mut cur, &mut subs, false);
    subs
}

#[allow(clippy::too_many_arguments)]
fn arc(out: &mut Vec<Pos2>, p0: Pos2, p1: Pos2, rx: f32, ry: f32, rot_deg: f32, large: bool, sweep: bool) {
    if p0.distance(p1) < 1e-4 {
        return;
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-4 || ry < 1e-4 {
        out.push(p1);
        return;
    }
    let phi = rot_deg.to_radians();
    let (cs, sn) = (phi.cos(), phi.sin());
    let dx = (p0.x - p1.x) / 2.0;
    let dy = (p0.y - p1.y) / 2.0;
    let x1 = cs * dx + sn * dy;
    let y1 = -sn * dx + cs * dy;
    let lam = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lam > 1.0 {
        rx *= lam.sqrt();
        ry *= lam.sqrt();
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut co = (num / den).max(0.0).sqrt();
    if large == sweep {
        co = -co;
    }
    let cxp = co * rx * y1 / ry;
    let cyp = -co * ry * x1 / rx;
    let cx = cs * cxp - sn * cyp + (p0.x + p1.x) / 2.0;
    let cy = sn * cxp + cs * cyp + (p0.y + p1.y) / 2.0;
    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let a = (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        a
    };
    let t1 = ang(1.0, 0.0, (x1 - cxp) / rx, (y1 - cyp) / ry);
    let mut dt = ang((x1 - cxp) / rx, (y1 - cyp) / ry, (-x1 - cxp) / rx, (-y1 - cyp) / ry);
    if !sweep && dt > 0.0 {
        dt -= std::f32::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f32::consts::TAU;
    }
    let n = ((dt.abs() / (std::f32::consts::PI / 12.0)).ceil() as usize).max(2);
    for k in 1..=n {
        let t = t1 + dt * k as f32 / n as f32;
        let (x, y) = (rx * t.cos(), ry * t.sin());
        out.push(Pos2::new(cs * x - sn * y + cx, sn * x + cs * y + cy));
    }
}
