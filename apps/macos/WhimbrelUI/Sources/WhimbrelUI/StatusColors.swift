import SwiftUI

// The colors that say where a client stands (issue 1403). One meaning per color, and a word and a shape always go with it.
//
// The colors are the skin's status colors (`WTheme.statusColor(_:mark:)`): each is checked on the page and the card, falls
// back to the text color when it would not read, and is the system's label color under High Contrast or Increase Contrast.

extension WTheme {
    /// The color for a row's status words and shape. Quiet is the secondary text color.
    public func threadInk(_ status: WThreadStatus) -> Color {
        switch status {
        case .overdue: return statusColor(.danger)
        case .dueSoon: return statusColor(.warning)
        case .waiting: return statusColor(.waiting)
        case .onTrack: return statusColor(.success)
        case .quiet: return textSecondary
        }
    }

    /// A mark's color: a due mark by how close it is, every other mark in the accent.
    public func markInk(_ mark: WThreadMark) -> Color {
        switch mark.tone {
        case .overdue: return statusColor(.danger, mark: true)
        case .dueSoon: return statusColor(.warning, mark: true)
        case .later: return textSecondary
        case nil: return accentPrimary
        }
    }
}
