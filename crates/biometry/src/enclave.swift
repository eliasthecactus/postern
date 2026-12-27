// Encrypts a key so that only this Mac's Secure Enclave can decrypt it, and only after a fingerprint.
//
// The enclave holds a private key that never leaves it. The sealed text carries that key in a form that only this
// enclave can read, so nothing has to go into the keychain, which would need a certificate from Apple.

import CryptoKit
import Foundation
import LocalAuthentication
import Security

private let failed: Int32 = -1
private let cancelled: Int32 = -2
private let lockedOut: Int32 = -3

private func bytes(_ start: UnsafePointer<UInt8>, _ count: Int) -> Data { Data(bytes: start, count: count) }

private func give(_ data: Data, _ out: UnsafeMutablePointer<UInt8>, _ capacity: Int) -> Int32 {
  guard data.count <= capacity else { return failed }
  data.copyBytes(to: out, count: data.count)
  return Int32(data.count)
}

private func wrapping(_ secret: SharedSecret, _ ours: Data, _ enclave: Data, _ label: Data) -> SymmetricKey {
  secret.hkdfDerivedSymmetricKey(
    using: SHA256.self, salt: ours + enclave, sharedInfo: Data("postern|enclave|1|".utf8) + label, outputByteCount: 32)
}

@_cdecl("postern_enclave_available")
public func available() -> Bool {
  SecureEnclave.isAvailable && LAContext().canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
}

/// Needs no fingerprint: only opening does. `guarded` is off in tests, where nobody can touch a sensor.
@_cdecl("postern_enclave_seal")
public func seal(
  _ label: UnsafePointer<UInt8>, _ labelCount: Int, _ secret: UnsafePointer<UInt8>, _ secretCount: Int,
  _ guarded: Bool, _ out: UnsafeMutablePointer<UInt8>, _ capacity: Int
) -> Int32 {
  // The key stops working when a finger is added, so someone who knows the Mac's password cannot add theirs.
  let flags: SecAccessControlCreateFlags = guarded ? [.privateKeyUsage, .biometryCurrentSet] : [.privateKeyUsage]
  let label = bytes(label, labelCount)
  guard
    let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly, flags, nil),
    let enclave = try? SecureEnclave.P256.KeyAgreement.PrivateKey(accessControl: access)
  else { return failed }
  let ours = P256.KeyAgreement.PrivateKey()
  let ourPublic = ours.publicKey.x963Representation
  let kept = enclave.dataRepresentation
  guard kept.count <= Int(UInt16.max),
    let shared = try? ours.sharedSecretFromKeyAgreement(with: enclave.publicKey)
  else { return failed }
  let key = wrapping(shared, ourPublic, enclave.publicKey.x963Representation, label)
  guard let box = try? AES.GCM.seal(bytes(secret, secretCount), using: key, authenticating: label).combined
  else { return failed }
  let text = Data([1, UInt8(kept.count >> 8), UInt8(kept.count & 0xff)]) + kept + ourPublic + box
  return give(text + Data(SHA256.hash(data: text)), out, capacity)
}

/// Shows the system's own dialog and waits for the answer. Must not run on the main thread.
@_cdecl("postern_enclave_open")
public func open(
  _ label: UnsafePointer<UInt8>, _ labelCount: Int, _ sealed: UnsafePointer<UInt8>, _ sealedCount: Int,
  _ reason: UnsafePointer<UInt8>, _ reasonCount: Int, _ out: UnsafeMutablePointer<UInt8>, _ capacity: Int
) -> Int32 {
  let publicCount = 65
  let whole = bytes(sealed, sealedCount)
  // CryptoKit does not report a damaged key, it ends the program. So damage is found before it gets there.
  let sealed = [UInt8](whole.dropLast(SHA256.byteCount))
  guard sealed.count > 3, sealed[0] == 1, SHA256.hash(data: sealed) == whole.suffix(SHA256.byteCount)
  else { return failed }
  let keptEnd = 3 + Int(sealed[1]) << 8 + Int(sealed[2])
  guard sealed.count > keptEnd + publicCount else { return failed }
  let label = bytes(label, labelCount)
  let ourPublic = Data(sealed[keptEnd..<keptEnd + publicCount])
  let context = LAContext()
  context.localizedReason = String(decoding: bytes(reason, reasonCount), as: UTF8.self)
  // An empty title removes the button that would ask for the Mac's password instead.
  context.localizedFallbackTitle = ""
  do {
    let enclave = try SecureEnclave.P256.KeyAgreement.PrivateKey(
      dataRepresentation: Data(sealed[3..<keptEnd]), authenticationContext: context)
    let shared = try enclave.sharedSecretFromKeyAgreement(with: P256.KeyAgreement.PublicKey(x963Representation: ourPublic))
    let key = wrapping(shared, ourPublic, enclave.publicKey.x963Representation, label)
    let box = try AES.GCM.SealedBox(combined: Data(sealed[(keptEnd + publicCount)...]))
    return give(try AES.GCM.open(box, using: key, authenticating: label), out, capacity)
  } catch let error as NSError {
    guard error.domain == LAErrorDomain else { return failed }
    switch LAError.Code(rawValue: error.code) {
    case .userCancel, .systemCancel, .appCancel, .userFallback: return cancelled
    case .biometryLockout: return lockedOut
    default: return failed
    }
  }
}
