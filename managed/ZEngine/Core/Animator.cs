using ZEngine.Interop;

namespace ZEngine
{
    // Plays animation clips and drives a state machine (see the AnimatorController asset).
    // Passed to animation event methods that take one parameter of this type.
    public sealed class AnimationEvent
    {
        public float time;
        public string functionName = "";
        public string stringParameter = "";
        public float floatParameter;
        public int intParameter;
    }

    public sealed class Animator : Behaviour
    {
        static readonly string[] s_layerIdx = { "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15" };
        static readonly string[] s_stateInLayer =
        {
            "CurrentStateInLayer:0", "CurrentStateInLayer:1", "CurrentStateInLayer:2", "CurrentStateInLayer:3",
            "CurrentStateInLayer:4", "CurrentStateInLayer:5", "CurrentStateInLayer:6", "CurrentStateInLayer:7",
            "CurrentStateInLayer:8", "CurrentStateInLayer:9", "CurrentStateInLayer:10", "CurrentStateInLayer:11",
            "CurrentStateInLayer:12", "CurrentStateInLayer:13", "CurrentStateInLayer:14", "CurrentStateInLayer:15",
        };
        static string LayerStr(int layer) => (uint)layer < (uint)s_layerIdx.Length ? s_layerIdx[layer] : layer.ToString();

        public float speed { get => Native.GetFloat(id, "speed", 1f); set => Native.SetFloat(id, "speed", value); }

        // Asset references ("builtin:..." or a GUID); assign a GUID string to swap the controller at runtime.
        public string controller { get => Native.GetString(id, "controller"); set => Native.SetString(id, "controller", value); }

        public bool Play(string stateName, float normalizedTime = 0f) => Native.Call(id, "Play", stateName, normalizedTime);
        public bool Play(string stateName, int layer, float normalizedTime) => Native.Call(id, "PlayInLayer", stateName + "|" + LayerStr(layer), normalizedTime);
        public int layerCount => (int)Native.CallFloat(id, "LayerCount", "");
        public float GetLayerWeight(int layer) => Native.CallFloat(id, "GetLayerWeight", LayerStr(layer));
        public void SetLayerWeight(int layer, float weight) => Native.Call(id, "SetLayerWeight", LayerStr(layer), weight);
        public string GetCurrentStateName(int layer)
            => Native.CallString(id, (uint)layer < (uint)s_stateInLayer.Length ? s_stateInLayer[layer] : "CurrentStateInLayer:" + layer);

        // Parameters go through one direct function (NativeApi.AnimParam): scripts set them every frame.
        public void SetFloat(string name, float value) => Param(0, name, value);
        public float GetFloat(string name) => Param(1, name, 0f);
        public void SetBool(string name, bool value) => Param(0, name, value ? 1f : 0f);
        public bool GetBool(string name) => Param(1, name, 0f) != 0f;
        public void SetInteger(string name, int value) => Param(0, name, value);
        public int GetInteger(string name) => (int)Param(1, name, 0f);
        public void SetTrigger(string name) => Param(2, name, 0f);
        public void ResetTrigger(string name) => Param(3, name, 0f);

        unsafe float Param(int op, string name, float value)
        {
            float r = 0f;
            byte* stack = stackalloc byte[128];
            if (Native.TryUtf8(name, new System.Span<byte>(stack, 128)))
                Native.Api.AnimParam(id, op, stack, value, &r);
            else
                fixed (byte* n = Native.Utf8(name)) Native.Api.AnimParam(id, op, n, value, &r);
            return r;
        }

        // Name of the state that is currently playing (empty before the first update).
        public string currentStateName => Native.CallString(id, "CurrentState");
        // Normalized time of the current state (1.0 = one full loop of its clip).
        public float normalizedTime => Native.CallFloat(id, "GetNormalizedTime");
        public bool isInTransition => Native.CallFloat(id, "IsInTransition") != 0f;
    }
}
