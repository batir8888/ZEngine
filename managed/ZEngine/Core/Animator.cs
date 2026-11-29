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
        public float speed { get => Native.GetFloat(id, "speed", 1f); set => Native.SetFloat(id, "speed", value); }

        // Asset references ("builtin:..." or a GUID); assign a GUID string to swap the controller at runtime.
        public string controller { get => Native.GetString(id, "controller"); set => Native.SetString(id, "controller", value); }

        public bool Play(string stateName, float normalizedTime = 0f) => Native.Call(id, "Play", stateName, normalizedTime);
        public bool Play(string stateName, int layer, float normalizedTime) => Native.Call(id, "PlayInLayer", stateName + "|" + layer, normalizedTime);
        public int layerCount => (int)Native.CallFloat(id, "LayerCount", "");
        public float GetLayerWeight(int layer) => Native.CallFloat(id, "GetLayerWeight", layer.ToString());
        public void SetLayerWeight(int layer, float weight) => Native.Call(id, "SetLayerWeight", layer.ToString(), weight);
        public string GetCurrentStateName(int layer) => Native.CallString(id, "CurrentStateInLayer:" + layer);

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
            fixed (byte* n = Native.Id(name)) Native.Api.AnimParam(id, op, n, value, &r);
            return r;
        }

        // Name of the state that is currently playing (empty before the first update).
        public string currentStateName => Native.CallString(id, "CurrentState");
        // Normalized time of the current state (1.0 = one full loop of its clip).
        public float normalizedTime => Native.CallFloat(id, "GetNormalizedTime");
        public bool isInTransition => Native.CallFloat(id, "IsInTransition") != 0f;
    }
}
