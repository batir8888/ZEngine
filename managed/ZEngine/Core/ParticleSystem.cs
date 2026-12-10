using System.IO;
using System.Text;
using System.Text.Json;
using ZEngine.Interop;

namespace ZEngine
{
    public sealed class ParticleSystem : Behaviour
    {
        public struct EmitParams
        {
            float3 _position;
            float3 _velocity;
            float _startLifetime;
            float _startSize;
            Color _startColor;
            float _rotation;
            float _angularVelocity;
            bool _hasPosition;
            bool _hasVelocity;
            bool _hasStartLifetime;
            bool _hasStartSize;
            bool _hasStartColor;
            bool _hasRotation;
            bool _hasAngularVelocity;

            public float3 position { get => _position; set { _position = value; _hasPosition = true; } }
            public float3 velocity { get => _velocity; set { _velocity = value; _hasVelocity = true; } }
            public float startLifetime { get => _startLifetime; set { _startLifetime = value; _hasStartLifetime = true; } }
            public float startSize { get => _startSize; set { _startSize = value; _hasStartSize = true; } }
            public Color startColor { get => _startColor; set { _startColor = value; _hasStartColor = true; } }
            public float rotation { get => _rotation; set { _rotation = value; _hasRotation = true; } }
            public float angularVelocity { get => _angularVelocity; set { _angularVelocity = value; _hasAngularVelocity = true; } }
            public bool applyShapeToPosition { get; set; }

            public void ResetPosition() => _hasPosition = false;
            public void ResetVelocity() => _hasVelocity = false;
            public void ResetStartLifetime() => _hasStartLifetime = false;
            public void ResetStartSize() => _hasStartSize = false;
            public void ResetStartColor() => _hasStartColor = false;
            public void ResetRotation() => _hasRotation = false;
            public void ResetAngularVelocity() => _hasAngularVelocity = false;

            internal string ToJson()
            {
                using var ms = new MemoryStream();
                using (var w = new Utf8JsonWriter(ms))
                {
                    w.WriteStartObject();
                    if (_hasPosition)
                    {
                        w.WriteStartArray("position");
                        w.WriteNumberValue(_position.x); w.WriteNumberValue(_position.y); w.WriteNumberValue(_position.z);
                        w.WriteEndArray();
                    }
                    if (_hasVelocity)
                    {
                        w.WriteStartArray("velocity");
                        w.WriteNumberValue(_velocity.x); w.WriteNumberValue(_velocity.y); w.WriteNumberValue(_velocity.z);
                        w.WriteEndArray();
                    }
                    if (_hasStartLifetime) w.WriteNumber("startLifetime", _startLifetime);
                    if (_hasStartSize) w.WriteNumber("startSize", _startSize);
                    if (_hasStartColor)
                    {
                        w.WriteStartArray("startColor");
                        w.WriteNumberValue(_startColor.r); w.WriteNumberValue(_startColor.g); w.WriteNumberValue(_startColor.b); w.WriteNumberValue(_startColor.a);
                        w.WriteEndArray();
                    }
                    if (_hasRotation) w.WriteNumber("rotation", _rotation);
                    if (_hasAngularVelocity) w.WriteNumber("angularVelocity", _angularVelocity);
                    if (applyShapeToPosition) w.WriteBoolean("applyShapeToPosition", true);
                    w.WriteEndObject();
                }
                return Encoding.UTF8.GetString(ms.ToArray());
            }
        }

        public bool isPlaying => Native.CallFloat(id, "IsPlaying") != 0f;
        public int particleCount => (int)Native.CallFloat(id, "ParticleCount");

        public void Play() => Native.Call(id, "Play");
        public void Stop(bool clear = false) => Native.Call(id, "Stop", "", clear ? 1f : 0f);
        public void Clear() => Native.Call(id, "Clear");
        public void Emit(int count) => Native.Call(id, "Emit", "", count);
        public void Emit(EmitParams emitParams, int count) => Native.Call(id, "Emit", emitParams.ToJson(), count);

        public float emissionRate { get => Native.GetFloat(id, "rate", 20f); set => Native.SetFloat(id, "rate", value); }
        public float duration { get => Native.GetFloat(id, "duration", 5f); set => Native.SetFloat(id, "duration", value); }
        public bool loop { get => Native.GetBool(id, "looping", true); set => Native.SetBool(id, "looping", value); }
        public float startLifetimeMin { get => Native.GetFloat(id, "lifetimeMin", 1f); set => Native.SetFloat(id, "lifetimeMin", value); }
        public float startLifetimeMax { get => Native.GetFloat(id, "lifetimeMax", 2f); set => Native.SetFloat(id, "lifetimeMax", value); }
        public float startSpeedMin { get => Native.GetFloat(id, "speedMin", 1f); set => Native.SetFloat(id, "speedMin", value); }
        public float startSpeedMax { get => Native.GetFloat(id, "speedMax", 3f); set => Native.SetFloat(id, "speedMax", value); }
        public float startSizeMin { get => Native.GetFloat(id, "sizeMin", 0.1f); set => Native.SetFloat(id, "sizeMin", value); }
        public float startSizeMax { get => Native.GetFloat(id, "sizeMax", 0.2f); set => Native.SetFloat(id, "sizeMax", value); }
        public float gravityModifier { get => Native.GetFloat(id, "gravity"); set => Native.SetFloat(id, "gravity", value); }
        public Color startColor { get => Native.GetColor(id, "startColor"); set => Native.SetColor(id, "startColor", value); }
        public Color endColor { get => Native.GetColor(id, "endColor"); set => Native.SetColor(id, "endColor", value); }
    }
}
