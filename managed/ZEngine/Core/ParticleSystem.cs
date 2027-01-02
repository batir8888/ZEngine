using System;
using System.IO;
using System.Text;
using System.Text.Json;
using ZEngine.Interop;

namespace ZEngine
{
    public sealed unsafe class ParticleSystem : Behaviour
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

            internal void WriteBinary(uint compId, int count, Span<byte> dst)
            {
                uint flags = (_hasPosition ? 1u : 0u)
                    | (_hasVelocity ? 2u : 0u)
                    | (_hasStartLifetime ? 4u : 0u)
                    | (_hasStartSize ? 8u : 0u)
                    | (_hasStartColor ? 16u : 0u)
                    | (_hasRotation ? 32u : 0u)
                    | (_hasAngularVelocity ? 64u : 0u)
                    | (applyShapeToPosition ? 128u : 0u);
                BitConverter.TryWriteBytes(dst.Slice(0, 4), compId);
                BitConverter.TryWriteBytes(dst.Slice(4, 4), count);
                BitConverter.TryWriteBytes(dst.Slice(8, 4), flags);
                BitConverter.TryWriteBytes(dst.Slice(12, 4), _position.x);
                BitConverter.TryWriteBytes(dst.Slice(16, 4), _position.y);
                BitConverter.TryWriteBytes(dst.Slice(20, 4), _position.z);
                BitConverter.TryWriteBytes(dst.Slice(24, 4), _velocity.x);
                BitConverter.TryWriteBytes(dst.Slice(28, 4), _velocity.y);
                BitConverter.TryWriteBytes(dst.Slice(32, 4), _velocity.z);
                BitConverter.TryWriteBytes(dst.Slice(36, 4), _startLifetime);
                BitConverter.TryWriteBytes(dst.Slice(40, 4), _startSize);
                BitConverter.TryWriteBytes(dst.Slice(44, 4), _startColor.r);
                BitConverter.TryWriteBytes(dst.Slice(48, 4), _startColor.g);
                BitConverter.TryWriteBytes(dst.Slice(52, 4), _startColor.b);
                BitConverter.TryWriteBytes(dst.Slice(56, 4), _startColor.a);
                BitConverter.TryWriteBytes(dst.Slice(60, 4), _rotation);
                BitConverter.TryWriteBytes(dst.Slice(64, 4), _angularVelocity);
            }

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
        public void Emit(EmitParams emitParams, int count)
        {
            if (Native.Api.BinaryOp != null)
            {
                byte* buf = stackalloc byte[68];
                emitParams.WriteBinary(id, count, new Span<byte>(buf, 68));
                Native.Api.BinaryOp(5, null, null, buf, 68, null, 0);
                return;
            }
            Native.Call(id, "Emit", emitParams.ToJson(), count);
        }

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
        public int maxParticles { get => Native.GetInt(id, "maxParticles", 1000); set => Native.SetInt(id, "maxParticles", value); }
        public bool worldSpace { get => Native.GetBool(id, "worldSpace", true); set => Native.SetBool(id, "worldSpace", value); }
        public int blend { get => Native.GetInt(id, "blend"); set => Native.SetInt(id, "blend", value); }
        public string texture { get => Native.GetString(id, "texture"); set => Native.SetString(id, "texture", value ?? ""); }

        // GPU simulation & volumetric/physics particle effects
        public bool gpuSimulation { get => Native.GetBool(id, "gpuSimulation"); set => Native.SetBool(id, "gpuSimulation", value); }
        public float noiseStrength { get => Native.GetFloat(id, "noiseStrength"); set => Native.SetFloat(id, "noiseStrength", value); }
        public float noiseFrequency { get => Native.GetFloat(id, "noiseFrequency", 0.5f); set => Native.SetFloat(id, "noiseFrequency", value); }
        public float drag { get => Native.GetFloat(id, "drag"); set => Native.SetFloat(id, "drag", value); }
        public bool depthCollision { get => Native.GetBool(id, "depthCollision"); set => Native.SetBool(id, "depthCollision", value); }
        public float collisionBounce { get => Native.GetFloat(id, "collisionBounce", 0.4f); set => Native.SetFloat(id, "collisionBounce", value); }
        public float softParticles { get => Native.GetFloat(id, "softParticles"); set => Native.SetFloat(id, "softParticles", value); }
        public float stretchBillboard { get => Native.GetFloat(id, "stretchBillboard"); set => Native.SetFloat(id, "stretchBillboard", value); }
        public string vectorField { get => Native.GetString(id, "vectorField"); set => Native.SetString(id, "vectorField", value ?? ""); }
        public void SetVectorField(Texture3D? field) => vectorField = field?.reference ?? "";
        public float vectorFieldIntensity { get => Native.GetFloat(id, "vectorFieldIntensity", 1f); set => Native.SetFloat(id, "vectorFieldIntensity", value); }
        public float3 vectorFieldSize { get => Native.GetVec3(id, "vectorFieldSize"); set => Native.SetVec3(id, "vectorFieldSize", value); }
    }
}
