package eu.shaffe.tomi.send

import eu.shaffe.tomi.security.KeyWrapper
import java.security.GeneralSecurityException
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/** Stands for the Android Keystore in unit tests: real AES-256-GCM with a random key and a fresh IV for each seal, so tampering is really refused. */
class SoftwareKeyWrapper(private val key: SecretKey = SecretKeySpec(ByteArray(32).also(SecureRandom()::nextBytes), "AES")) : KeyWrapper {
    var lost = false

    override fun seal(plain: ByteArray, aad: ByteArray): ByteArray {
        val iv = ByteArray(IV_BYTES).also(SecureRandom()::nextBytes)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key, GCMParameterSpec(128, iv))
        cipher.updateAAD(aad)
        return iv + cipher.doFinal(plain)
    }

    override fun open(sealed: ByteArray, aad: ByteArray): ByteArray {
        if (lost || sealed.size < IV_BYTES + 16) throw GeneralSecurityException("cannot open")
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed.copyOfRange(0, IV_BYTES)))
        cipher.updateAAD(aad)
        return cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES)
    }

    private companion object {
        const val IV_BYTES = 12
    }
}
