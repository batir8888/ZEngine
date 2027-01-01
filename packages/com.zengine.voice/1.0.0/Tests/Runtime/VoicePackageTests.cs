using System;
using ZEnginePackages.Voice;

namespace ZEnginePackages.Voice.Tests
{
    public static class VoicePackageSelfTests
    {
        public static bool RunAll(out string error)
        {
            error = "";
            var codec = new ImaAdpcmCodec();
            float[] src = new float[480];
            for (int i = 0; i < src.Length; i++)
                src[i] = MathF.Sin(2f * MathF.PI * 440f * i / 24000f) * 0.6f;

            byte[] enc = new byte[ImaAdpcmCodec.EncodedLength(src.Length)];
            int encLen = codec.Encode(src, enc);
            if (encLen != 244) { error = $"Expected 244 ADPCM bytes, got {encLen}"; return false; }

            float[] dec = new float[480];
            int decLen = codec.Decode(enc, src.Length, dec);
            if (decLen != 480) { error = $"Expected 480 decoded samples, got {decLen}"; return false; }

            double errSq = 0, sigSq = 0;
            for (int i = 0; i < src.Length; i++)
            {
                double d = src[i] - dec[i];
                errSq += d * d;
                sigSq += src[i] * src[i];
            }
            double snrDb = 10.0 * Math.Log10(sigSq / Math.Max(errSq, 1e-12));
            if (snrDb < 20.0) { error = $"ADPCM SNR too low: {snrDb:F1} dB"; return false; }

            string tok = VoiceToken.Create("secret", "user-1", "world*", 600);
            if (!VoiceToken.Verify("secret", tok, "user-1")) { error = "Token verification failed"; return false; }
            if (VoiceToken.Verify("wrong", tok, "user-1")) { error = "Wrong secret accepted"; return false; }
            return true;
        }
    }
}
