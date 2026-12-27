using System;
using ZEngine.Transforms;

namespace ZEngine.Networking
{
    public static class NetworkInterpolation
    {
        public static LocalTransform LerpTransform(LocalTransform from, LocalTransform to, float t)
            => LocalTransform.FromPositionRotationScale(math.lerp(from.Position, to.Position, t),
                math.slerp(from.Rotation, to.Rotation, t), math.lerp(from.Scale, to.Scale, t));
    }

    // One instance per remote state. Sample using the estimated current server tick, including its fractional
    // part. A fixed delay absorbs out-of-order arrivals. Pass maxDelayTicks and arrival times to adapt to jitter.
    public sealed class InterpolationBuffer<T> where T : unmanaged
    {
        readonly SnapshotHistory<T> _history;
        readonly double _baseDelay, _maxDelay;
        double _playhead;
        double? _previousTransit;

        public int Count => _history.Count;
        public double JitterTicks { get; private set; }
        public double DelayTicks => Math.Min(_maxDelay, _baseDelay + 2 * JitterTicks);

        public InterpolationBuffer(Func<T, T, float, T> interpolate, int capacity = 32,
            double delayTicks = 2, double? maxDelayTicks = null)
        {
            if (!double.IsFinite(delayTicks) || delayTicks < 0) throw new ArgumentOutOfRangeException(nameof(delayTicks));
            _baseDelay = delayTicks;
            _maxDelay = maxDelayTicks ?? delayTicks;
            if (!double.IsFinite(_maxDelay) || _maxDelay < delayTicks) throw new ArgumentOutOfRangeException(nameof(maxDelayTicks));
            _history = new SnapshotHistory<T>(interpolate, capacity);
        }

        public void Clear()
        {
            _history.Clear();
            _previousTransit = null;
            JitterTicks = _playhead = 0;
        }

        public bool Push(ulong tick, T state) => _history.Insert(tick, state);

        // arrivalTick is a monotonic local clock scaled to server ticks. Its origin cancels in the
        // difference of transit times. Late snapshots can fill gaps without distorting the jitter estimate.
        public bool Push(ulong tick, T state, double arrivalTick)
        {
            if (!double.IsFinite(arrivalTick)) throw new ArgumentOutOfRangeException(nameof(arrivalTick));
            if (!_history.Insert(tick, state)) return false;
            if (tick == _history.Newest)
            {
                double transit = arrivalTick - tick;
                if (_previousTransit is double previous)
                    JitterTicks += (Math.Abs(transit - previous) - JitterTicks) / 16;
                _previousTransit = transit;
            }
            return true;
        }

        // Hold the newest known state on underrun. A growing delay never moves the playhead backwards.
        public bool TrySample(double serverTick, out T state)
        {
            state = default;
            if (Count == 0 || !double.IsFinite(serverTick)) return false;
            _playhead = Math.Clamp(Math.Max(_playhead, serverTick - DelayTicks), _history.Oldest, _history.Newest);
            return _history.TrySample(_playhead, out state);
        }
    }

    // Historical server hitboxes or other value snapshots. Test against the returned copy without mutating
    // the live simulation. The server chooses maxRewindTicks and validates the shot and its timestamp.
    public sealed class LagHistory<T> where T : unmanaged
    {
        readonly SnapshotHistory<T> _history;

        public LagHistory(Func<T, T, float, T> interpolate, int capacity = 128)
            => _history = new SnapshotHistory<T>(interpolate, capacity);

        public void Clear() => _history.Clear();

        public void Record(ulong tick, T state)
        {
            if (_history.Count > 0 && tick <= _history.Newest) throw new ArgumentOutOfRangeException(nameof(tick));
            _history.Insert(tick, state);
        }

        public bool TryRewind(double tick, ulong currentTick, uint maxRewindTicks, out T state)
        {
            state = default;
            return tick <= currentTick && currentTick - tick <= maxRewindTicks && _history.TrySample(tick, out state);
        }
    }

    // Bounded, tick-sorted ring. In-order appends are O(1), reordering moves only the newer entries.
    sealed class SnapshotHistory<T> where T : unmanaged
    {
        readonly Func<T, T, float, T> _interpolate;
        readonly (ulong Tick, T State)[] _frames;
        int _start;

        internal SnapshotHistory(Func<T, T, float, T> interpolate, int capacity)
        {
            if (capacity < 2) throw new ArgumentOutOfRangeException(nameof(capacity));
            _interpolate = interpolate ?? throw new ArgumentNullException(nameof(interpolate));
            _frames = new (ulong, T)[capacity];
        }

        ref (ulong Tick, T State) At(int i) => ref _frames[(_start + i) % _frames.Length];
        internal int Count { get; private set; }
        internal ulong Oldest => At(0).Tick;
        internal ulong Newest => At(Count - 1).Tick;

        internal void Clear() => _start = Count = 0;

        internal bool Insert(ulong tick, T state)
        {
            int i = Count;
            while (i > 0 && At(i - 1).Tick > tick) i--;
            if (i > 0 && At(i - 1).Tick == tick) return false;
            if (Count == _frames.Length)
            {
                if (i == 0) return false;
                _start = (_start + 1) % _frames.Length;
                Count--;
                i--;
            }
            for (int j = Count; j > i; j--) At(j) = At(j - 1);
            At(i) = (tick, state);
            Count++;
            return true;
        }

        internal bool TrySample(double tick, out T state)
        {
            state = default;
            if (Count == 0 || !double.IsFinite(tick) || tick < Oldest || tick > Newest) return false;
            int lo = 0, hi = Count - 1;
            while (hi > lo + 1)
            {
                int mid = lo + (hi - lo) / 2;
                if (At(mid).Tick <= tick) lo = mid;
                else hi = mid;
            }
            ref var a = ref At(lo);
            ref var b = ref At(hi);
            if (tick == a.Tick) state = a.State;
            else if (tick == b.Tick) state = b.State;
            else state = _interpolate(a.State, b.State, (float)((tick - a.Tick) / (b.Tick - a.Tick)));
            return true;
        }
    }
}
