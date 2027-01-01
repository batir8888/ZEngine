using System;

namespace ZEnginePackages.Voice
{
    /// <summary>
    /// Zero-allocation microphone input preprocessor: 1st-order 80 Hz high-pass filter (removes DC offset,
    /// desk rumble and fan hum) plus soft-clip limiter before VAD and encoding.
    /// </summary>
    public sealed class VoiceInputPreprocessor
    {
        float _prevIn;
        float _prevOut;
        float _alpha = 0.979f;
        int _sampleRate = 24000;

        public void Configure(int sampleRate, float cutoffHz = 80f)
        {
            _sampleRate = Math.Clamp(sampleRate, 8000, 48000);
            float dt = 1f / _sampleRate;
            float rc = 1f / (2f * MathF.PI * Math.Clamp(cutoffHz, 20f, 300f));
            _alpha = rc / (rc + dt);
        }

        public void ProcessInPlace(Span<float> samples, float gain, bool enableHighPass)
        {
            for (int i = 0; i < samples.Length; i++)
            {
                float x = samples[i];
                if (enableHighPass)
                {
                    float y = _alpha * (_prevOut + x - _prevIn);
                    _prevIn = x;
                    _prevOut = y;
                    x = y;
                }
                x *= gain;
                // Smooth soft limiter above +/- 0.85 to prevent harsh digital clipping.
                if (x > 0.85f || x < -0.85f)
                    x = MathF.Tanh(x);
                samples[i] = x;
            }
        }

        public void Reset()
        {
            _prevIn = 0f;
            _prevOut = 0f;
        }
    }

    /// <summary>
    /// RMS/dBFS Voice Activity Detector with configurable noise gate threshold and hangover release timer.
    /// </summary>
    public sealed class VoiceActivityDetector
    {
        /// <summary>Activation threshold in dBFS (typical range: -50 to -25 dB).</summary>
        public float ThresholdDb { get; set; } = -42f;
        /// <summary>Seconds to keep transmitting after speech drops below threshold (prevents word clipping).</summary>
        public float HoldSeconds { get; set; } = 0.25f;

        /// <summary>Current frame level in dBFS (-96..0).</summary>
        public float LastDb { get; private set; } = -96f;
        /// <summary>Normalized smoothed speaking level [0..1] suitable for UI meters.</summary>
        public float Level { get; private set; }
        /// <summary>True when voice activity is currently open.</summary>
        public bool IsVoiceActive { get; private set; }

        float _holdRemaining;

        public bool ProcessFrame(ReadOnlySpan<float> samples, float frameDurationSeconds)
        {
            if (samples.IsEmpty)
            {
                IsVoiceActive = false;
                return false;
            }
            double sumSq = 0;
            for (int i = 0; i < samples.Length; i++)
            {
                float s = samples[i];
                sumSq += (double)s * s;
            }
            float rms = MathF.Sqrt((float)(sumSq / samples.Length));
            float db = rms > 1e-6f ? 20f * MathF.Log10(rms) : -96f;
            LastDb = Math.Clamp(db, -96f, 0f);
            float norm = Math.Clamp((LastDb + 60f) / 60f, 0f, 1f);
            Level = norm > Level ? norm : Level * 0.85f + norm * 0.15f;

            if (LastDb >= ThresholdDb)
            {
                _holdRemaining = HoldSeconds;
                IsVoiceActive = true;
            }
            else if (_holdRemaining > 0f)
            {
                _holdRemaining = Math.Max(0f, _holdRemaining - frameDurationSeconds);
                IsVoiceActive = _holdRemaining > 0f;
            }
            else
            {
                IsVoiceActive = false;
            }
            return IsVoiceActive;
        }

        public void Reset()
        {
            _holdRemaining = 0f;
            IsVoiceActive = false;
            LastDb = -96f;
            Level = 0f;
        }
    }

    /// <summary>
    /// Sequence-reordering jitter buffer for one remote speaker with simple packet-loss concealment (PLC).
    /// </summary>
    public sealed class VoiceJitterBuffer
    {
        struct Slot
        {
            public bool Occupied;
            public uint Sequence;
            public int SampleCount;
            public float[] Samples;
        }

        readonly Slot[] _slots;
        readonly int _targetFrames;
        readonly int _maxFrameSamples;
        readonly float[] _lastFrame;
        int _lastFrameSamples;
        int _consecutiveLosses;
        bool _initialized;
        bool _primed;
        uint _nextPlaySeq;
        int _queuedCount;

        public int QueuedFrames => _queuedCount;
        public int DroppedLate { get; private set; }
        public int ConcealedLost { get; private set; }

        public VoiceJitterBuffer(int capacityFrames = 16, int targetDelayFrames = 3, int maxFrameSamples = 960)
        {
            if (capacityFrames < 4) capacityFrames = 4;
            _slots = new Slot[capacityFrames];
            for (int i = 0; i < capacityFrames; i++)
                _slots[i].Samples = new float[maxFrameSamples];
            _targetFrames = Math.Clamp(targetDelayFrames, 1, capacityFrames / 2);
            _maxFrameSamples = maxFrameSamples;
            _lastFrame = new float[maxFrameSamples];
        }

        public void Reset()
        {
            for (int i = 0; i < _slots.Length; i++) _slots[i].Occupied = false;
            _initialized = false;
            _primed = false;
            _queuedCount = 0;
            _consecutiveLosses = 0;
            _lastFrameSamples = 0;
        }

        public void Push(uint seq, ReadOnlySpan<float> samples)
        {
            int count = Math.Min(samples.Length, _maxFrameSamples);
            if (count <= 0) return;

            if (!_initialized)
            {
                _initialized = true;
                _nextPlaySeq = seq;
                _primed = false;
            }
            else
            {
                int delta = unchecked((int)(seq - _nextPlaySeq));
                if (delta < 0)
                {
                    // Late packet or new talkspurt after silence gap?
                    if (delta < -_slots.Length)
                    {
                        Reset();
                        _initialized = true;
                        _nextPlaySeq = seq;
                    }
                    else
                    {
                        DroppedLate++;
                        return;
                    }
                }
                else if (delta >= _slots.Length)
                {
                    // Big forward jump (new talkspurt): re-anchor playout sequence.
                    Reset();
                    _initialized = true;
                    _nextPlaySeq = seq;
                }
            }

            int idx = (int)(seq % (uint)_slots.Length);
            ref var slot = ref _slots[idx];
            if (!slot.Occupied) _queuedCount++;
            slot.Occupied = true;
            slot.Sequence = seq;
            slot.SampleCount = count;
            samples.Slice(0, count).CopyTo(slot.Samples);

            if (!_primed && _queuedCount >= _targetFrames)
                _primed = true;
        }

        /// <summary>
        /// Pops the next in-order audio frame (or generates a decayed PLC frame for brief 1-2 packet losses).
        /// Returns 0 when the talkspurt is idle or still priming.
        /// </summary>
        public int Pop(Span<float> destination)
        {
            if (!_initialized || !_primed) return 0;

            int idx = (int)(_nextPlaySeq % (uint)_slots.Length);
            ref var slot = ref _slots[idx];
            if (slot.Occupied && slot.Sequence == _nextPlaySeq)
            {
                int n = Math.Min(slot.SampleCount, destination.Length);
                slot.Samples.AsSpan(0, n).CopyTo(destination);
                slot.Samples.AsSpan(0, n).CopyTo(_lastFrame);
                _lastFrameSamples = n;
                slot.Occupied = false;
                _queuedCount = Math.Max(0, _queuedCount - 1);
                _nextPlaySeq = unchecked(_nextPlaySeq + 1);
                _consecutiveLosses = 0;
                return n;
            }

            if (_queuedCount == 0)
            {
                // Talkspurt ended naturally: wait for next talkspurt to prime.
                _primed = false;
                return 0;
            }

            // Missing frame while newer frames are already queued: conceal up to 2 frames smoothly.
            _nextPlaySeq = unchecked(_nextPlaySeq + 1);
            _consecutiveLosses++;
            ConcealedLost++;
            if (_consecutiveLosses <= 2 && _lastFrameSamples > 0)
            {
                int n = Math.Min(_lastFrameSamples, destination.Length);
                float gain = _consecutiveLosses == 1 ? 0.6f : 0.25f;
                for (int i = 0; i < n; i++) destination[i] = _lastFrame[i] * gain;
                return n;
            }
            return 0;
        }
    }
}
