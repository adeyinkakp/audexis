//
//  CloudAuthConfig.swift
//  audexis
//
//  Created by Kp on 10/20/26.
//

import Foundation

enum CloudAuthConfiguration {
    static var origin: String {
        #if DEBUG
            Bundle.main.object(forInfoDictionaryKey: "AudexisAuthOrigin") as? String
                ?? "http://localhost:4321"
        #else
            "https://www.audexis.app"
        #endif
    }
}
