//! Line icons for `<img src="icon:NAME">`, drawn in the colour of the text around them.

/// The inside of a 24 by 24 drawing.
pub fn shape(name: &str) -> Option<&'static str> {
    Some(match name {
        "folder" => r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" fill="currentColor" fill-opacity=".25"/>"#,
        "file" => r#"<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/>"#,
        "text" => r#"<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4M9 12h6M9 16h6"/>"#,
        "image" => r#"<rect x="3" y="5" width="18" height="14" rx="2"/><circle cx="9" cy="10" r="1.6"/><path d="M4 18l5-4 3 2 4-4 5 5"/>"#,
        "music" => r#"<circle cx="7" cy="18" r="2.5"/><circle cx="17" cy="16" r="2.5"/><path d="M9.500 18V6l10-2v12"/>"#,
        "archive" => r#"<rect x="3" y="4" width="18" height="5" rx="1"/><path d="M5 9v11h14V9M10 13h4"/>"#,
        "up" => r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#,
        "back" => r#"<path d="M19 12H5M11 6l-6 6 6 6"/>"#,
        "plus" => r#"<path d="M12 5v14M5 12h14"/>"#,
        "close" => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
        "trash" => r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/>"#,
        "edit" => r#"<path d="M4 20l1-4L16 5l3 3L8 19zM14 7l3 3"/>"#,
        "search" => r#"<circle cx="11" cy="11" r="6"/><path d="M20 20l-4.500-4.500"/>"#,
        "home" => r#"<path d="M4 11l8-7 8 7v9h-5v-6H9v6H4z"/>"#,
        "terminal" => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 9l3 3-3 3M12.500 15H17"/>"#,
        "notes" => r#"<rect x="5" y="4" width="14" height="17" rx="2"/><path d="M9 2.500v3M15 2.500v3M8.500 11h7M8.500 15h5"/>"#,
        "grid" => r#"<rect x="4" y="4" width="6" height="6" rx="1.500" fill="currentColor"/><rect x="14" y="4" width="6" height="6" rx="1.500" fill="currentColor"/><rect x="4" y="14" width="6" height="6" rx="1.500" fill="currentColor"/><rect x="14" y="14" width="6" height="6" rx="1.500" fill="currentColor"/>"#,
        "screen" => r#"<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/>"#,
        "server" => r#"<rect x="4" y="4" width="16" height="7" rx="2"/><rect x="4" y="13" width="16" height="7" rx="2"/><path d="M8 7.500h.01M8 16.500h.01"/>"#,
        "wifi" => r#"<path d="M2.500 9.500a14 14 0 0 1 19 0M6 13a9 9 0 0 1 12 0M9.300 16.300a4 4 0 0 1 5.400 0M12 19.500h.01"/>"#,
        "lock" => r#"<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>"#,
        "power" => r#"<path d="M12 3v8M6.500 7a8 8 0 1 0 11 0"/>"#,
        "retry" => r#"<path d="M20 12a8 8 0 1 1-2.500-5.800M20 3v5h-5"/>"#,
        "wake" => r#"<path d="M13 2L5 14h6l-1 8 8-12h-6z"/>"#,
        "log" => r#"<path d="M5 6h14M5 10h14M5 14h9M5 18h11"/>"#,
        "check" => r#"<path d="M5 12.500l4.500 4.500L19 7.500"/>"#,
        "app" => r#"<rect x="4" y="4" width="16" height="16" rx="4"/><path d="M4 9h16"/>"#,
        "users" => r#"<circle cx="9" cy="8" r="3.500"/><path d="M2.500 20a6.500 6.500 0 0 1 13 0M16 4.800a3.500 3.500 0 0 1 0 6.400M18 14.500a6.500 6.500 0 0 1 3.500 5.500"/>"#,
        _ => return None,
    })
}
