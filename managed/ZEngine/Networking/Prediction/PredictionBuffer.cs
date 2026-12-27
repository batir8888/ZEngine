using System;

namespace ZEngine.Networking
{
    // One instance per locally controlled object. Simulate is a pure, fixed-step function shared with the
    // server. It can run several times for the same input, so play sounds and emit events outside it.
    public sealed class PredictionBuffer<TState, TInput> where TState : unmanaged where TInput : unmanaged
    {
        readonly Func<TState, TInput, TState> _simulate;
        readonly (ulong Tick, TInput Input)[] _commands;
        int _first;
        ulong _discardedThrough;

        public TState State { get; private set; }
        public ulong LatestTick { get; private set; }
        public ulong AcknowledgedTick { get; private set; }
        public int PendingCount { get; private set; }

        public PredictionBuffer(TState initialState, Func<TState, TInput, TState> simulate,
            int capacity = 128, ulong initialTick = 0)
        {
            ArgumentOutOfRangeException.ThrowIfNegativeOrZero(capacity);
            _simulate = simulate ?? throw new ArgumentNullException(nameof(simulate));
            _commands = new (ulong, TInput)[capacity];
            Reset(initialState, initialTick);
        }

        public void Reset(TState state, ulong initialTick = 0)
        {
            State = state;
            LatestTick = AcknowledgedTick = _discardedThrough = initialTick;
            _first = PendingCount = 0;
        }

        public TState Predict(ulong tick, TInput input)
        {
            if (tick <= LatestTick) throw new ArgumentOutOfRangeException(nameof(tick));
            TState predicted = _simulate(State, input);
            if (PendingCount == _commands.Length)
            {
                _discardedThrough = _commands[_first].Tick;
                _first = (_first + 1) % _commands.Length;
                PendingCount--;
            }
            _commands[(_first + PendingCount) % _commands.Length] = (tick, input);
            PendingCount++;
            LatestTick = tick;
            return State = predicted;
        }

        // Include recent unacknowledged commands alongside the newest one to survive datagram loss.
        public bool TryGetInput(ulong tick, out TInput input)
        {
            for (int i = PendingCount - 1; i >= 0; --i)
            {
                var command = _commands[(_first + i) % _commands.Length];
                if (command.Tick < tick) break;
                if (command.Tick == tick)
                {
                    input = command.Input;
                    return true;
                }
            }
            input = default;
            return false;
        }

        // The acknowledgement refers to the last input consumed by the server, including missing inputs it
        // replaced. Ignore stale corrections and ones that would need commands already evicted from the ring.
        public bool Reconcile(ulong acknowledgedTick, TState authoritativeState)
        {
            if (acknowledgedTick <= AcknowledgedTick || acknowledgedTick < _discardedThrough) return false;
            int consumed = 0;
            for (int i = 0; i < PendingCount; ++i)
            {
                var command = _commands[(_first + i) % _commands.Length];
                if (command.Tick <= acknowledgedTick) consumed++;
                else authoritativeState = _simulate(authoritativeState, command.Input);
            }
            _first = (_first + consumed) % _commands.Length;
            PendingCount -= consumed;
            AcknowledgedTick = acknowledgedTick;
            LatestTick = Math.Max(LatestTick, acknowledgedTick);
            State = authoritativeState;
            return true;
        }
    }

    // Server-side jitter buffer for one peer's contiguous command ticks. Validate the sender, ownership
    // and command values before Push. Start consuming after a short lead and consume once per server tick.
    public sealed class InputBuffer<TInput> where TInput : unmanaged
    {
        readonly (ulong Tick, TInput Input)[] _commands;
        public ulong AcknowledgedTick { get; private set; }
        public int Count { get; private set; }

        public InputBuffer(int capacity = 128, ulong initialTick = 0)
        {
            ArgumentOutOfRangeException.ThrowIfNegativeOrZero(capacity);
            _commands = new (ulong, TInput)[capacity];
            AcknowledgedTick = initialTick;
        }

        public void Reset(ulong initialTick = 0)
        {
            Array.Clear(_commands);
            AcknowledgedTick = initialTick;
            Count = 0;
        }

        public bool Push(ulong tick, TInput input)
        {
            if (tick <= AcknowledgedTick || tick - AcknowledgedTick > (ulong)_commands.Length) return false;
            ref var slot = ref _commands[tick % (ulong)_commands.Length];
            if (slot.Tick == tick) return false;
            slot = (tick, input);
            Count++;
            return true;
        }

        // A missing command consumes its slot too. Apply a neutral input on false and acknowledge the tick.
        public bool Consume(out TInput input)
        {
            AcknowledgedTick = checked(AcknowledgedTick + 1);
            ref var slot = ref _commands[AcknowledgedTick % (ulong)_commands.Length];
            bool received = slot.Tick == AcknowledgedTick;
            if (received) Count--;
            input = received ? slot.Input : default;
            slot = default;
            return received;
        }
    }
}
