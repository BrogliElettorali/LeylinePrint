//! macOS glass: an NSVisualEffectView behind the transparent Metal layer, so
//! the desktop shows through a frosted blur under the translucent UI fills.

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub fn install(window: &winit::window::Window) {
    // eframe runs the app on the main thread
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else {
        return;
    };
    // rwh 0.6 hands us the NSView; walk up to its NSWindow
    let ns_view = unsafe { &*(h.ns_view.as_ptr() as *const NSView) };
    let Some(ns_window) = ns_view.window() else {
        return;
    };
    let Some(content) = ns_window.contentView() else {
        return;
    };
    // the contentView hosts the Metal layer, so subviews of it would cover the
    // egui content — attach the blur to its superview, behind the contentView
    let Some(parent) = (unsafe { content.superview() }) else {
        return;
    };

    let effect = NSVisualEffectView::new(mtm);
    effect.setMaterial(NSVisualEffectMaterial::UnderWindowBackground);
    effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    effect.setState(NSVisualEffectState::Active);
    effect.setFrame(content.frame());
    effect.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    parent.addSubview(&effect);
    parent.addSubview_positioned_relativeTo(&effect, NSWindowOrderingMode::Below, Some(&content));
}
