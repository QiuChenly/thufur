import CoreGraphics
import Foundation
import ImageIO
import ThufurManager

struct PreviewImage: @unchecked Sendable {
  let image: CGImage
  let sequence: UInt64

  static func load(from url: URL) -> PreviewImage? {
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
    else { return nil }
    return PreviewImage(image: image, sequence: 0)
  }
}

extension PreviewImage {
  init?(frame: ThufurFrame) {
    guard let pixels = frame.data else { return nil }
    let data = Data(bytes: pixels, count: frame.length)
    guard let provider = CGDataProvider(data: data as CFData),
      let image = CGImage(
        width: Int(frame.width), height: Int(frame.height), bitsPerComponent: 8,
        bitsPerPixel: 32, bytesPerRow: Int(frame.stride), space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: [
          .byteOrder32Little, CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue),
        ],
        provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    else { return nil }
    self.init(image: image, sequence: frame.sequence)
  }
}
