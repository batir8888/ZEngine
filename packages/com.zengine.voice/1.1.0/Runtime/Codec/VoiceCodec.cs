using System;
using static System.Buffers.Binary.BinaryPrimitives;

namespace ZEnginePackages.Voice
{
    /// <summary>Pluggable voice codec interface (zero heap allocations on hot encode/decode paths).</summary>
    public interface IVoiceCodec
    {
        VoiceCodecId CodecId { get; }
        int Encode(ReadOnlySpan<float> pcmMono, Span<byte> output);
        int Decode(ReadOnlySpan<byte> encoded, int expectedSamples, Span<float> pcmMono);
    }

    /// <summary>
    /// Self-contained per-frame IMA-ADPCM codec (~4 bits/sample: 65.6 kbps at 16 kHz, 97.6 kbps at 24 kHz).
    /// Each frame carries its own 4-byte state header so lost UDP packets never desync subsequent frames.
    /// Wire layout: [predictor: i16 LE][stepIndex: u8 (0..88)][reserved: u8][nibbles: frameSamples/2 bytes].
    /// </summary>
    public sealed class ImaAdpcmCodec : IVoiceCodec
    {
        static readonly int[] IndexTable =
        {
            -1, -1, -1, -1, 2, 4, 6, 8,
            -1, -1, -1, -1, 2, 4, 6, 8,
        };

        static readonly int[] StepTable =
        {
            7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31,
            34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143,
            157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658,
            724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024,
            3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899,
            15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
        };

        int _encStepIndex;

        public VoiceCodecId CodecId => VoiceCodecId.ImaAdpcm;

        public static int EncodedLength(int sampleCount) => 4 + (sampleCount / 2);

        public int Encode(ReadOnlySpan<float> pcmMono, Span<byte> output)
        {
            int n = pcmMono.Length;
            if (n == 0) return 0;
            int outLen = EncodedLength(n);
            if (output.Length < outLen) throw new ArgumentException("Output buffer too small.", nameof(output));

            int predictor = FloatToI16(pcmMono[0]);
            int stepIndex = Math.Clamp(_encStepIndex, 0, 88);
            if (n > 1)
            {
                // Avoid initial slope overload on talkspurt onset by adapting stepIndex to the initial delta.
                int firstDelta = Math.Abs(FloatToI16(pcmMono[1]) - predictor);
                if (firstDelta > StepTable[stepIndex] * 2)
                {
                    int target = firstDelta / 2;
                    while (stepIndex < 88 && StepTable[stepIndex] < target) stepIndex++;
                }
            }
            WriteInt16LittleEndian(output.Slice(0, 2), (short)predictor);
            output[2] = (byte)stepIndex;
            output[3] = 0;

            int bytePos = 4;
            bool highNibble = false;
            byte curByte = 0;

            for (int i = 1; i < n; i++)
            {
                int sample = FloatToI16(pcmMono[i]);
                int step = StepTable[stepIndex];
                int diff = sample - predictor;
                int nibble = 0;
                if (diff < 0)
                {
                    nibble = 8;
                    diff = -diff;
                }
                int vpdiff = step >> 3;
                if (diff >= step) { nibble |= 4; diff -= step; vpdiff += step; }
                step >>= 1;
                if (diff >= step) { nibble |= 2; diff -= step; vpdiff += step; }
                step >>= 1;
                if (diff >= step) { nibble |= 1; vpdiff += step; }

                predictor = (nibble & 8) != 0 ? predictor - vpdiff : predictor + vpdiff;
                predictor = Math.Clamp(predictor, short.MinValue, short.MaxValue);
                stepIndex = Math.Clamp(stepIndex + IndexTable[nibble], 0, 88);

                if (!highNibble)
                {
                    curByte = (byte)(nibble & 0x0F);
                    highNibble = true;
                }
                else
                {
                    output[bytePos++] = (byte)(curByte | ((nibble & 0x0F) << 4));
                    highNibble = false;
                }
            }

            if (highNibble && bytePos < outLen)
                output[bytePos++] = curByte;

            _encStepIndex = stepIndex;
            return outLen;
        }

        public int Decode(ReadOnlySpan<byte> encoded, int expectedSamples, Span<float> pcmMono)
        {
            if (encoded.Length < 4 || expectedSamples <= 0 || pcmMono.Length < expectedSamples) return 0;
            int predictor = ReadInt16LittleEndian(encoded.Slice(0, 2));
            int stepIndex = Math.Clamp((int)encoded[2], 0, 88);
            pcmMono[0] = predictor * (1f / 32768f);

            int outIdx = 1;
            for (int b = 4; b < encoded.Length && outIdx < expectedSamples; b++)
            {
                byte packed = encoded[b];
                DecodeNibble(packed & 0x0F, ref predictor, ref stepIndex);
                pcmMono[outIdx++] = predictor * (1f / 32768f);
                if (outIdx < expectedSamples)
                {
                    DecodeNibble((packed >> 4) & 0x0F, ref predictor, ref stepIndex);
                    pcmMono[outIdx++] = predictor * (1f / 32768f);
                }
            }
            return outIdx;
        }

        static void DecodeNibble(int nibble, ref int predictor, ref int stepIndex)
        {
            int step = StepTable[stepIndex];
            int vpdiff = step >> 3;
            if ((nibble & 4) != 0) vpdiff += step;
            if ((nibble & 2) != 0) vpdiff += step >> 1;
            if ((nibble & 1) != 0) vpdiff += step >> 2;
            predictor = (nibble & 8) != 0 ? predictor - vpdiff : predictor + vpdiff;
            predictor = Math.Clamp(predictor, short.MinValue, short.MaxValue);
            stepIndex = Math.Clamp(stepIndex + IndexTable[nibble], 0, 88);
        }

        static int FloatToI16(float s)
        {
            float clamped = Math.Clamp(s, -1f, 1f);
            return (int)MathF.Round(clamped * 32767f);
        }
    }

    /// <summary>Uncompressed 16-bit PCM codec (useful for LAN or codec A/B testing).</summary>
    public sealed class Pcm16Codec : IVoiceCodec
    {
        public VoiceCodecId CodecId => VoiceCodecId.Pcm16;

        public int Encode(ReadOnlySpan<float> pcmMono, Span<byte> output)
        {
            int bytes = pcmMono.Length * 2;
            if (output.Length < bytes) throw new ArgumentException("Output buffer too small.", nameof(output));
            for (int i = 0; i < pcmMono.Length; i++)
            {
                short s = (short)MathF.Round(Math.Clamp(pcmMono[i], -1f, 1f) * 32767f);
                WriteInt16LittleEndian(output.Slice(i * 2, 2), s);
            }
            return bytes;
        }

        public int Decode(ReadOnlySpan<byte> encoded, int expectedSamples, Span<float> pcmMono)
        {
            int n = Math.Min(expectedSamples, Math.Min(encoded.Length / 2, pcmMono.Length));
            for (int i = 0; i < n; i++)
                pcmMono[i] = ReadInt16LittleEndian(encoded.Slice(i * 2, 2)) * (1f / 32768f);
            return n;
        }
    }
}
