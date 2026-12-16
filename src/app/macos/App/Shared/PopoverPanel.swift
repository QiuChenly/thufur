import SwiftUI

struct PopoverPanel<Content: View>: View {
  var title: String?
  let width: CGFloat
  @ViewBuilder let content: Content

  var body: some View {
    VStack(alignment: .leading) {
      if let title { Text(title).font(.headline) }
      content
    }
    .fixedSize(horizontal: false, vertical: true)
    .frame(width: width, alignment: .leading)
    .padding()
  }
}
