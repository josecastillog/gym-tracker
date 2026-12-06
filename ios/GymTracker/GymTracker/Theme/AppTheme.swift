import SwiftUI
import UIKit

enum AppTheme {
    /// Deep charcoal canvas in Dark Mode; clean warm off-white in Light Mode.
    static let canvas = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.04, green: 0.04, blue: 0.05, alpha: 1)
            : UIColor(red: 0.96, green: 0.96, blue: 0.97, alpha: 1)
    })

    /// Elevated card surface.
    static let surface = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.11, green: 0.11, blue: 0.12, alpha: 1)
            : UIColor.white
    })

    /// Subtle elevated highlight for active input fields or pills.
    static let surfaceElevated = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.17, green: 0.17, blue: 0.19, alpha: 1)
            : UIColor(red: 0.94, green: 0.94, blue: 0.96, alpha: 1)
    })

    /// Sculpted hairline card border.
    static let hairline = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor.white.withAlphaComponent(0.08)
            : UIColor.black.withAlphaComponent(0.06)
    })

    /// Single signature accent: Signal Orange.
    static let accent = Color(red: 1.0, green: 0.42, blue: 0.12)
    static let accentSoft = Color(red: 1.0, green: 0.42, blue: 0.12).opacity(0.15)
}
