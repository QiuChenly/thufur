import AppKit
import SwiftUI

/// The background occupies only the guest viewport, excluding the titlebar.
struct DisplayWindowSizing: NSViewRepresentable {
  let imageSize: CGSize
  let keepAspectRatio: Bool
  let physicalResolution: Bool
  var autoFitGuest = true
  func makeNSView(context: Context) -> DisplayWindowView { DisplayWindowView() }
  func updateNSView(_ view: DisplayWindowView, context: Context) {
    view.imageSize = imageSize
    view.keepAspectRatio = keepAspectRatio
    view.physicalResolution = physicalResolution
    view.autoFitGuest = autoFitGuest
    view.updateSizing()
  }
  static func dismantleNSView(_ view: DisplayWindowView, coordinator: ()) {
    view.restoreDelegate()
  }
}

final class DisplayWindowView: NSView {
  static func current(in view: NSView? = NSApp.keyWindow?.contentView) -> DisplayWindowView? {
    guard let view else { return nil }
    if let display = view as? DisplayWindowView { return display }
    return view.subviews.lazy.compactMap { current(in: $0) }.first
  }

  var imageSize = CGSize.zero
  private var appliedImageSize = CGSize.zero
  var keepAspectRatio = false
  var physicalResolution = false
  var autoFitGuest = true
  private var updatePending = false
  private weak var boundWindow: NSWindow?
  private var sizingDelegate: DisplaySizingDelegate?

  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    if boundWindow !== window { restoreDelegate() }
    updateSizing()
  }

  override func layout() {
    super.layout()
    if keepAspectRatio { updateSizing() }
  }

  override func viewDidChangeBackingProperties() {
    super.viewDidChangeBackingProperties()
    updateSizing()
  }

  func restoreDelegate() {
    if let sizingDelegate, boundWindow?.delegate === sizingDelegate {
      boundWindow?.delegate = sizingDelegate.original
    }
    sizingDelegate = nil
    boundWindow = nil
  }

  func updateSizing() {
    guard !updatePending else { return }
    updatePending = true
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.updatePending = false
      self.applySizing()
    }
  }

  private func applySizing() {
    guard let window, bounds.width > 0, bounds.height > 0 else { return }
    let hasImage = imageSize.width > 0 && imageSize.height > 0
    if keepAspectRatio && hasImage {
      if window.delegate !== sizingDelegate || sizingDelegate == nil {
        restoreDelegate()
        let delegate = DisplaySizingDelegate(view: self, original: window.delegate)
        boundWindow = window
        sizingDelegate = delegate
        window.delegate = delegate
      }
    } else {
      restoreDelegate()
    }
    guard autoFitGuest, hasImage, !window.styleMask.contains(.fullScreen) else { return }
    let imageSize = imageSizeInPoints
    let changed = imageSize != appliedImageSize
    guard changed || keepAspectRatio else { return }
    appliedImageSize = imageSize
    let target =
      changed ? frameSize(for: imageSize) : constrainedSize(window.frame.size)
    guard
      abs(target.width - window.frame.width) > 0.5
        || abs(target.height - window.frame.height) > 0.5
    else { return }
    resize(to: target)
  }

  func matchGuestSize() {
    guard imageSize.width > 0, imageSize.height > 0 else { return }
    resize(to: frameSize(for: imageSizeInPoints))
  }
  func matchAspectRatio() {
    guard let window, imageSize.width > 0, imageSize.height > 0 else { return }
    resize(to: constrainedSize(window.frame.size))
  }
  private func resize(to target: CGSize) {
    guard let window, !window.styleMask.contains(.fullScreen) else { return }
    var frame = CGRect(
      x: window.frame.minX, y: window.frame.maxY - target.height,
      width: target.width, height: target.height)
    if let screen = window.screen?.visibleFrame {
      frame.origin.x = max(screen.minX, min(frame.minX, screen.maxX - frame.width))
      frame.origin.y = max(screen.minY, min(frame.minY, screen.maxY - frame.height))
    }
    window.setFrame(frame, display: true)
  }

  private var chrome: CGSize {
    guard let window else { return .zero }
    return CGSize(
      width: window.frame.width - bounds.width, height: window.frame.height - bounds.height)
  }

  private var imageSizeInPoints: CGSize {
    physicalResolution ? convertFromBacking(imageSize) : imageSize
  }

  func constrainedSize(_ proposed: CGSize) -> CGSize {
    let chrome = chrome
    return frameSize(
      for: CGSize(
        width: max(1, proposed.width - chrome.width),
        height: max(1, proposed.height - chrome.height)))
  }

  private func frameSize(for viewport: CGSize) -> CGSize {
    guard let window else { return viewport }
    let imageSize = imageSizeInPoints
    let chrome = chrome
    let minimum = window.minSize
    let minimumScale = max(
      max(1, minimum.width - chrome.width) / imageSize.width,
      max(1, minimum.height - chrome.height) / imageSize.height)
    var scale = max(
      minimumScale, min(viewport.width / imageSize.width, viewport.height / imageSize.height))
    if let screen = window.screen?.visibleFrame {
      scale = min(
        scale,
        min(
          (screen.width - chrome.width) / imageSize.width,
          (screen.height - chrome.height) / imageSize.height))
    }
    return CGSize(
      width: imageSize.width * scale + chrome.width,
      height: imageSize.height * scale + chrome.height)
  }
}

/// Preserve SwiftUI's window lifecycle delegate while constraining live resizing.
private final class DisplaySizingDelegate: NSObject, NSWindowDelegate {
  weak var view: DisplayWindowView?
  let original: (any NSWindowDelegate)?
  init(view: DisplayWindowView, original: (any NSWindowDelegate)?) {
    self.view = view
    self.original = original
  }

  func windowWillResize(_ sender: NSWindow, to frameSize: NSSize) -> NSSize {
    let proposed = original?.windowWillResize?(sender, to: frameSize) ?? frameSize
    guard let view, view.keepAspectRatio, view.imageSize.width > 0,
      view.imageSize.height > 0, !sender.styleMask.contains(.fullScreen)
    else { return proposed }
    return view.constrainedSize(proposed)
  }

  override func responds(to selector: Selector!) -> Bool {
    super.responds(to: selector) || original?.responds(to: selector) == true
  }

  override func forwardingTarget(for selector: Selector!) -> Any? {
    original?.responds(to: selector) == true ? original : super.forwardingTarget(for: selector)
  }
}
