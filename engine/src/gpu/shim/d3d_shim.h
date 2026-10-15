// Prism Engine — the Direct3D 11 / DXGI / D3DCompiler subset the renderer uses, declared for Linux.
//
// The Windows build includes the real SDK headers; on Linux the same Renderer.cpp compiles against these
// declarations, and the implementation behind them (engine/src/gpu/vk_*.cpp) runs on Vulkan with shaders
// compiled by DXC to SPIR-V. Only what the engine calls exists here: the interfaces are not complete D3D11.
//
// Names, enum values and structure layouts follow the SDK so that code written for D3D11 compiles unchanged.
#pragma once

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <type_traits>
#include <utility>

#if defined(__x86_64__) || defined(__i386__)
#include <immintrin.h>
#define YieldProcessor() _mm_pause()
#else
#define YieldProcessor() ((void)0)
#endif

// ------------------------------------------------------------------------------------------------ base types
typedef int32_t HRESULT;
typedef int BOOL;
typedef uint32_t UINT;
typedef int32_t INT;
typedef float FLOAT;
typedef uint8_t BYTE;
typedef uint8_t UINT8;
typedef uint16_t UINT16;
typedef uint32_t DWORD;
typedef uint64_t UINT64;
typedef int32_t LONG;
typedef uint32_t ULONG;
typedef uint16_t WORD;
typedef size_t SIZE_T;
typedef const char* LPCSTR;
typedef const void* LPCVOID;
typedef void* LPVOID;
typedef wchar_t WCHAR;
typedef const wchar_t* LPCWSTR;
struct HWND__;
typedef HWND__* HWND;

#ifndef TRUE
#define TRUE 1
#define FALSE 0
#endif
#ifndef MAX_PATH
#define MAX_PATH 260
#endif
#define WINAPI
#define STDMETHODCALLTYPE
#define S_OK ((HRESULT)0)
#define S_FALSE ((HRESULT)1)
#define E_FAIL ((HRESULT)0x80004005)
#define E_NOTIMPL ((HRESULT)0x80004001)
#define E_NOINTERFACE ((HRESULT)0x80004002)
#define E_INVALIDARG ((HRESULT)0x80070057)
#define E_OUTOFMEMORY ((HRESULT)0x8007000E)
#define DXGI_ERROR_WAS_STILL_DRAWING ((HRESULT)0x887A000A)
#define DXGI_ERROR_DEVICE_REMOVED ((HRESULT)0x887A0005)
#define SUCCEEDED(hr) (((HRESULT)(hr)) >= 0)
#define FAILED(hr) (((HRESULT)(hr)) < 0)

struct GUID {
    uint32_t Data1;
    uint16_t Data2, Data3;
    uint8_t Data4[8];
};
typedef GUID IID;
typedef const GUID& REFIID;
inline bool operator==(const GUID& a, const GUID& b) { return std::memcmp(&a, &b, sizeof(GUID)) == 0; }
inline bool operator!=(const GUID& a, const GUID& b) { return !(a == b); }

struct D3D11_RECT_ { LONG left, top, right, bottom; };
typedef D3D11_RECT_ RECT;
typedef RECT D3D11_RECT;

// ------------------------------------------------------------------------------------------------ COM
struct IUnknown {
    virtual HRESULT QueryInterface(REFIID iid, void** out) = 0;
    virtual ULONG AddRef() = 0;
    virtual ULONG Release() = 0;
protected:
    ~IUnknown() = default;
};

namespace prism_shim {
// Interface identity: every interface type has a distinct id; the numbers are private to this shim.
template <class T> struct IidOf;   // specialised through PRISM_SHIM_IID
}  // namespace prism_shim

#define PRISM_SHIM_IID(Type, N)                                                                         \
    struct Type;                                                                                        \
    namespace prism_shim {                                                                              \
    template <> struct IidOf<Type> {                                                                    \
        static const GUID& Get() { static const GUID g{0x50524D00u + N, 0x3d11, 0x4d11, {0, 0, 0, 0, 0, 0, 0, (uint8_t)N}}; return g; } \
    };                                                                                                  \
    }

#define __uuidof(T) (::prism_shim::IidOf<T>::Get())

namespace prism_shim {
template <class T> const GUID& IidFromPtrPtr(T**) { return IidOf<T>::Get(); }
template <class T> void** VoidPtrPtr(T** pp) { return reinterpret_cast<void**>(pp); }
}  // namespace prism_shim
#define IID_PPV_ARGS(pp) ::prism_shim::IidFromPtrPtr(pp), ::prism_shim::VoidPtrPtr(pp)

namespace Microsoft {
namespace WRL {
template <class T>
class ComPtr {
public:
    ComPtr() = default;
    ComPtr(std::nullptr_t) {}
    ComPtr(T* p) : p_(p) { if (p_) p_->AddRef(); }
    ComPtr(const ComPtr& o) : p_(o.p_) { if (p_) p_->AddRef(); }
    ComPtr(ComPtr&& o) noexcept : p_(o.p_) { o.p_ = nullptr; }
    template <class U, class = std::enable_if_t<std::is_convertible_v<U*, T*>>>
    ComPtr(const ComPtr<U>& o) : p_(o.Get()) { if (p_) p_->AddRef(); }
    ~ComPtr() { InternalRelease(); }
    ComPtr& operator=(std::nullptr_t) { InternalRelease(); return *this; }
    ComPtr& operator=(T* p) { if (p_ != p) { ComPtr(p).Swap(*this); } return *this; }
    ComPtr& operator=(const ComPtr& o) { if (p_ != o.p_) ComPtr(o).Swap(*this); return *this; }
    ComPtr& operator=(ComPtr&& o) noexcept { ComPtr(std::move(o)).Swap(*this); return *this; }
    void Swap(ComPtr& o) { std::swap(p_, o.p_); }

    T* Get() const { return p_; }
    T* operator->() const { return p_; }
    explicit operator bool() const { return p_ != nullptr; }
    bool operator==(std::nullptr_t) const { return p_ == nullptr; }
    bool operator!=(std::nullptr_t) const { return p_ != nullptr; }
    bool operator==(const ComPtr& o) const { return p_ == o.p_; }
    bool operator!=(const ComPtr& o) const { return p_ != o.p_; }

    // Like WRL's ComPtrRef: taking the address releases what is held, so it can be a create function's out parameter.
    T** operator&() { InternalRelease(); return &p_; }
    T* const* GetAddressOf() const { return &p_; }
    T** GetAddressOf() { return &p_; }
    T** ReleaseAndGetAddressOf() { InternalRelease(); return &p_; }
    unsigned long Reset() { return InternalRelease(); }
    T* Detach() { T* t = p_; p_ = nullptr; return t; }
    void Attach(T* p) { InternalRelease(); p_ = p; }

    template <class U>
    HRESULT As(ComPtr<U>* out) const {
        if (!p_) return E_NOINTERFACE;
        U* raw = nullptr;
        HRESULT hr = p_->QueryInterface(prism_shim::IidOf<U>::Get(), reinterpret_cast<void**>(&raw));
        if (SUCCEEDED(hr)) out->Attach(raw);
        return hr;
    }

    // `x.As(&other)`: with a ComPtr's operator& the argument is a raw interface pointer-pointer.
    template <class U>
    HRESULT As(U** out) const {
        if (!p_) return E_NOINTERFACE;
        return p_->QueryInterface(prism_shim::IidOf<U>::Get(), reinterpret_cast<void**>(out));
    }

private:
    unsigned long InternalRelease() {
        unsigned long r = 0;
        if (p_) { T* t = p_; p_ = nullptr; r = t->Release(); }
        return r;
    }
    T* p_ = nullptr;
};
}  // namespace WRL
}  // namespace Microsoft

// ------------------------------------------------------------------------------------------------ DXGI
enum DXGI_FORMAT : UINT {
    DXGI_FORMAT_UNKNOWN = 0,
    DXGI_FORMAT_R32G32B32A32_FLOAT = 2,
    DXGI_FORMAT_R32G32B32_FLOAT = 6,
    DXGI_FORMAT_R16G16B16A16_FLOAT = 10,
    DXGI_FORMAT_R32G32_FLOAT = 16,
    DXGI_FORMAT_R8G8B8A8_TYPELESS = 27,
    DXGI_FORMAT_R8G8B8A8_UNORM = 28,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB = 29,
    DXGI_FORMAT_R8G8B8A8_UINT = 30,
    DXGI_FORMAT_R32_TYPELESS = 39,
    DXGI_FORMAT_D32_FLOAT = 40,
    DXGI_FORMAT_R32_FLOAT = 41,
    DXGI_FORMAT_R32_UINT = 42,
    DXGI_FORMAT_R16_UINT = 57,
    DXGI_FORMAT_BC1_TYPELESS = 70,
    DXGI_FORMAT_BC1_UNORM = 71,
    DXGI_FORMAT_BC1_UNORM_SRGB = 72,
    DXGI_FORMAT_BC3_TYPELESS = 76,
    DXGI_FORMAT_BC3_UNORM = 77,
    DXGI_FORMAT_BC3_UNORM_SRGB = 78,
    DXGI_FORMAT_B8G8R8A8_UNORM = 87,
    DXGI_FORMAT_B8G8R8A8_UNORM_SRGB = 91,
};

struct DXGI_SAMPLE_DESC { UINT Count; UINT Quality; };
typedef UINT DXGI_USAGE;
#define DXGI_USAGE_RENDER_TARGET_OUTPUT 0x20u
#define DXGI_USAGE_SHADER_INPUT 0x10u

enum DXGI_SCALING { DXGI_SCALING_STRETCH = 0 };
enum DXGI_SWAP_EFFECT { DXGI_SWAP_EFFECT_DISCARD = 0, DXGI_SWAP_EFFECT_FLIP_DISCARD = 4 };
enum DXGI_ALPHA_MODE { DXGI_ALPHA_MODE_UNSPECIFIED = 0 };
enum DXGI_SWAP_CHAIN_FLAG { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING = 2 };
#define DXGI_PRESENT_ALLOW_TEARING 0x200u
#define DXGI_MWA_NO_ALT_ENTER (1 << 1)
enum DXGI_FEATURE { DXGI_FEATURE_PRESENT_ALLOW_TEARING = 0 };
enum DXGI_GPU_PREFERENCE { DXGI_GPU_PREFERENCE_UNSPECIFIED = 0, DXGI_GPU_PREFERENCE_MINIMUM_POWER = 1, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE = 2 };
enum DXGI_MEMORY_SEGMENT_GROUP { DXGI_MEMORY_SEGMENT_GROUP_LOCAL = 0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL = 1 };

struct DXGI_SWAP_CHAIN_DESC1 {
    UINT Width, Height;
    DXGI_FORMAT Format;
    BOOL Stereo;
    DXGI_SAMPLE_DESC SampleDesc;
    DXGI_USAGE BufferUsage;
    UINT BufferCount;
    DXGI_SCALING Scaling;
    DXGI_SWAP_EFFECT SwapEffect;
    DXGI_ALPHA_MODE AlphaMode;
    UINT Flags;
};
struct LUID { DWORD LowPart; LONG HighPart; };
struct DXGI_ADAPTER_DESC {
    WCHAR Description[128];
    UINT VendorId, DeviceId, SubSysId, Revision;
    SIZE_T DedicatedVideoMemory, DedicatedSystemMemory, SharedSystemMemory;
    LUID AdapterLuid;
};
struct DXGI_QUERY_VIDEO_MEMORY_INFO { UINT64 Budget, CurrentUsage, AvailableForReservation, CurrentReservation; };

// ------------------------------------------------------------------------------------------------ D3D11 enums
enum D3D_FEATURE_LEVEL { D3D_FEATURE_LEVEL_11_0 = 0xb000, D3D_FEATURE_LEVEL_11_1 = 0xb100 };
enum D3D_DRIVER_TYPE { D3D_DRIVER_TYPE_UNKNOWN = 0, D3D_DRIVER_TYPE_HARDWARE = 1, D3D_DRIVER_TYPE_REFERENCE = 2, D3D_DRIVER_TYPE_NULL = 3, D3D_DRIVER_TYPE_SOFTWARE = 4, D3D_DRIVER_TYPE_WARP = 5 };
#define D3D11_SDK_VERSION 7
#define D3D11_CREATE_DEVICE_DEBUG 0x2u
#define D3D11_CREATE_DEVICE_BGRA_SUPPORT 0x20u

enum D3D11_USAGE { D3D11_USAGE_DEFAULT = 0, D3D11_USAGE_IMMUTABLE = 1, D3D11_USAGE_DYNAMIC = 2, D3D11_USAGE_STAGING = 3 };
enum D3D11_BIND_FLAG : UINT {
    D3D11_BIND_VERTEX_BUFFER = 0x1, D3D11_BIND_INDEX_BUFFER = 0x2, D3D11_BIND_CONSTANT_BUFFER = 0x4, D3D11_BIND_SHADER_RESOURCE = 0x8,
    D3D11_BIND_STREAM_OUTPUT = 0x10, D3D11_BIND_RENDER_TARGET = 0x20, D3D11_BIND_DEPTH_STENCIL = 0x40, D3D11_BIND_UNORDERED_ACCESS = 0x80
};
enum D3D11_CPU_ACCESS_FLAG : UINT { D3D11_CPU_ACCESS_WRITE = 0x10000, D3D11_CPU_ACCESS_READ = 0x20000 };
enum D3D11_RESOURCE_MISC_FLAG : UINT { D3D11_RESOURCE_MISC_GENERATE_MIPS = 0x1, D3D11_RESOURCE_MISC_BUFFER_STRUCTURED = 0x40 };
enum D3D11_MAP { D3D11_MAP_READ = 1, D3D11_MAP_WRITE = 2, D3D11_MAP_READ_WRITE = 3, D3D11_MAP_WRITE_DISCARD = 4, D3D11_MAP_WRITE_NO_OVERWRITE = 5 };
enum D3D11_CLEAR_FLAG : UINT { D3D11_CLEAR_DEPTH = 0x1, D3D11_CLEAR_STENCIL = 0x2 };
enum D3D11_FILL_MODE { D3D11_FILL_WIREFRAME = 2, D3D11_FILL_SOLID = 3 };
enum D3D11_CULL_MODE { D3D11_CULL_NONE = 1, D3D11_CULL_FRONT = 2, D3D11_CULL_BACK = 3 };
enum D3D11_COMPARISON_FUNC {
    D3D11_COMPARISON_NEVER = 1, D3D11_COMPARISON_LESS = 2, D3D11_COMPARISON_EQUAL = 3, D3D11_COMPARISON_LESS_EQUAL = 4,
    D3D11_COMPARISON_GREATER = 5, D3D11_COMPARISON_NOT_EQUAL = 6, D3D11_COMPARISON_GREATER_EQUAL = 7, D3D11_COMPARISON_ALWAYS = 8
};
enum D3D11_DEPTH_WRITE_MASK { D3D11_DEPTH_WRITE_MASK_ZERO = 0, D3D11_DEPTH_WRITE_MASK_ALL = 1 };
enum D3D11_STENCIL_OP {
    D3D11_STENCIL_OP_KEEP = 1, D3D11_STENCIL_OP_ZERO = 2, D3D11_STENCIL_OP_REPLACE = 3, D3D11_STENCIL_OP_INCR_SAT = 4,
    D3D11_STENCIL_OP_DECR_SAT = 5, D3D11_STENCIL_OP_INVERT = 6, D3D11_STENCIL_OP_INCR = 7, D3D11_STENCIL_OP_DECR = 8
};
enum D3D11_BLEND {
    D3D11_BLEND_ZERO = 1, D3D11_BLEND_ONE = 2, D3D11_BLEND_SRC_COLOR = 3, D3D11_BLEND_INV_SRC_COLOR = 4, D3D11_BLEND_SRC_ALPHA = 5,
    D3D11_BLEND_INV_SRC_ALPHA = 6, D3D11_BLEND_DEST_ALPHA = 7, D3D11_BLEND_INV_DEST_ALPHA = 8, D3D11_BLEND_DEST_COLOR = 9,
    D3D11_BLEND_INV_DEST_COLOR = 10, D3D11_BLEND_SRC_ALPHA_SAT = 11
};
enum D3D11_BLEND_OP { D3D11_BLEND_OP_ADD = 1, D3D11_BLEND_OP_SUBTRACT = 2, D3D11_BLEND_OP_REV_SUBTRACT = 3, D3D11_BLEND_OP_MIN = 4, D3D11_BLEND_OP_MAX = 5 };
enum D3D11_COLOR_WRITE_ENABLE { D3D11_COLOR_WRITE_ENABLE_RED = 1, D3D11_COLOR_WRITE_ENABLE_GREEN = 2, D3D11_COLOR_WRITE_ENABLE_BLUE = 4,
                                D3D11_COLOR_WRITE_ENABLE_ALPHA = 8, D3D11_COLOR_WRITE_ENABLE_ALL = 15 };
enum D3D11_FILTER {
    D3D11_FILTER_MIN_MAG_MIP_POINT = 0,
    D3D11_FILTER_MIN_MAG_POINT_MIP_LINEAR = 0x1,
    D3D11_FILTER_MIN_POINT_MAG_LINEAR_MIP_POINT = 0x4,
    D3D11_FILTER_MIN_POINT_MAG_MIP_LINEAR = 0x5,
    D3D11_FILTER_MIN_LINEAR_MAG_MIP_POINT = 0x10,
    D3D11_FILTER_MIN_LINEAR_MAG_POINT_MIP_LINEAR = 0x11,
    D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT = 0x14,
    D3D11_FILTER_MIN_MAG_MIP_LINEAR = 0x15,
    D3D11_FILTER_ANISOTROPIC = 0x55,
    D3D11_FILTER_COMPARISON_MIN_MAG_MIP_POINT = 0x80,
    D3D11_FILTER_COMPARISON_MIN_MAG_LINEAR_MIP_POINT = 0x94,
    D3D11_FILTER_COMPARISON_MIN_MAG_MIP_LINEAR = 0x95,
    D3D11_FILTER_COMPARISON_ANISOTROPIC = 0xd5,
};
enum D3D11_TEXTURE_ADDRESS_MODE {
    D3D11_TEXTURE_ADDRESS_WRAP = 1, D3D11_TEXTURE_ADDRESS_MIRROR = 2, D3D11_TEXTURE_ADDRESS_CLAMP = 3, D3D11_TEXTURE_ADDRESS_BORDER = 4,
    D3D11_TEXTURE_ADDRESS_MIRROR_ONCE = 5
};
#define D3D11_FLOAT32_MAX 3.402823466e+38f

enum D3D11_INPUT_CLASSIFICATION { D3D11_INPUT_PER_VERTEX_DATA = 0, D3D11_INPUT_PER_INSTANCE_DATA = 1 };
enum D3D11_PRIMITIVE_TOPOLOGY {
    D3D11_PRIMITIVE_TOPOLOGY_UNDEFINED = 0, D3D11_PRIMITIVE_TOPOLOGY_POINTLIST = 1, D3D11_PRIMITIVE_TOPOLOGY_LINELIST = 2,
    D3D11_PRIMITIVE_TOPOLOGY_LINESTRIP = 3, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST = 4, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP = 5
};
enum D3D11_RTV_DIMENSION { D3D11_RTV_DIMENSION_UNKNOWN = 0, D3D11_RTV_DIMENSION_BUFFER = 1, D3D11_RTV_DIMENSION_TEXTURE2D = 4, D3D11_RTV_DIMENSION_TEXTURE2DARRAY = 5 };
enum D3D11_DSV_DIMENSION { D3D11_DSV_DIMENSION_UNKNOWN = 0, D3D11_DSV_DIMENSION_TEXTURE2D = 3, D3D11_DSV_DIMENSION_TEXTURE2DARRAY = 4 };
enum D3D_SRV_DIMENSION { D3D11_SRV_DIMENSION_UNKNOWN = 0, D3D11_SRV_DIMENSION_BUFFER = 1, D3D11_SRV_DIMENSION_TEXTURE2D = 4,
                         D3D11_SRV_DIMENSION_TEXTURE2DARRAY = 5, D3D11_SRV_DIMENSION_TEXTURECUBE = 9, D3D11_SRV_DIMENSION_BUFFEREX = 11 };
typedef D3D_SRV_DIMENSION D3D11_SRV_DIMENSION;
enum D3D11_UAV_DIMENSION { D3D11_UAV_DIMENSION_UNKNOWN = 0, D3D11_UAV_DIMENSION_BUFFER = 1, D3D11_UAV_DIMENSION_TEXTURE2D = 4 };
enum D3D11_QUERY { D3D11_QUERY_EVENT = 0, D3D11_QUERY_OCCLUSION = 1, D3D11_QUERY_TIMESTAMP = 2, D3D11_QUERY_TIMESTAMP_DISJOINT = 3 };
#define D3D11_ASYNC_GETDATA_DONOTFLUSH 0x1u

// ------------------------------------------------------------------------------------------------ D3D11 structures
struct D3D11_BUFFER_DESC {
    UINT ByteWidth;
    D3D11_USAGE Usage;
    UINT BindFlags;
    UINT CPUAccessFlags;
    UINT MiscFlags;
    UINT StructureByteStride;
};
struct D3D11_TEXTURE2D_DESC {
    UINT Width, Height, MipLevels, ArraySize;
    DXGI_FORMAT Format;
    DXGI_SAMPLE_DESC SampleDesc;
    D3D11_USAGE Usage;
    UINT BindFlags, CPUAccessFlags, MiscFlags;
};
struct D3D11_SUBRESOURCE_DATA { const void* pSysMem; UINT SysMemPitch; UINT SysMemSlicePitch; };
struct D3D11_MAPPED_SUBRESOURCE { void* pData; UINT RowPitch; UINT DepthPitch; };
struct D3D11_BOX { UINT left, top, front, right, bottom, back; };
struct D3D11_VIEWPORT { FLOAT TopLeftX, TopLeftY, Width, Height, MinDepth, MaxDepth; };
struct D3D11_INPUT_ELEMENT_DESC {
    LPCSTR SemanticName;
    UINT SemanticIndex;
    DXGI_FORMAT Format;
    UINT InputSlot;
    UINT AlignedByteOffset;
    D3D11_INPUT_CLASSIFICATION InputSlotClass;
    UINT InstanceDataStepRate;
};
struct D3D11_RASTERIZER_DESC {
    D3D11_FILL_MODE FillMode;
    D3D11_CULL_MODE CullMode;
    BOOL FrontCounterClockwise;
    INT DepthBias;
    FLOAT DepthBiasClamp;
    FLOAT SlopeScaledDepthBias;
    BOOL DepthClipEnable;
    BOOL ScissorEnable;
    BOOL MultisampleEnable;
    BOOL AntialiasedLineEnable;
};
struct D3D11_DEPTH_STENCILOP_DESC {
    D3D11_STENCIL_OP StencilFailOp, StencilDepthFailOp, StencilPassOp;
    D3D11_COMPARISON_FUNC StencilFunc;
};
struct D3D11_DEPTH_STENCIL_DESC {
    BOOL DepthEnable;
    D3D11_DEPTH_WRITE_MASK DepthWriteMask;
    D3D11_COMPARISON_FUNC DepthFunc;
    BOOL StencilEnable;
    UINT8 StencilReadMask, StencilWriteMask;
    D3D11_DEPTH_STENCILOP_DESC FrontFace, BackFace;
};
struct D3D11_RENDER_TARGET_BLEND_DESC {
    BOOL BlendEnable;
    D3D11_BLEND SrcBlend, DestBlend;
    D3D11_BLEND_OP BlendOp;
    D3D11_BLEND SrcBlendAlpha, DestBlendAlpha;
    D3D11_BLEND_OP BlendOpAlpha;
    UINT8 RenderTargetWriteMask;
};
struct D3D11_BLEND_DESC {
    BOOL AlphaToCoverageEnable;
    BOOL IndependentBlendEnable;
    D3D11_RENDER_TARGET_BLEND_DESC RenderTarget[8];
};
struct D3D11_SAMPLER_DESC {
    D3D11_FILTER Filter;
    D3D11_TEXTURE_ADDRESS_MODE AddressU, AddressV, AddressW;
    FLOAT MipLODBias;
    UINT MaxAnisotropy;
    D3D11_COMPARISON_FUNC ComparisonFunc;
    FLOAT BorderColor[4];
    FLOAT MinLOD, MaxLOD;
};
struct D3D11_RENDER_TARGET_VIEW_DESC {
    DXGI_FORMAT Format;
    D3D11_RTV_DIMENSION ViewDimension;
    union {
        struct { UINT MipSlice; } Texture2D;
        struct { UINT MipSlice, FirstArraySlice, ArraySize; } Texture2DArray;
    };
};
struct D3D11_DEPTH_STENCIL_VIEW_DESC {
    DXGI_FORMAT Format;
    D3D11_DSV_DIMENSION ViewDimension;
    UINT Flags;
    union {
        struct { UINT MipSlice; } Texture2D;
        struct { UINT MipSlice, FirstArraySlice, ArraySize; } Texture2DArray;
    };
};
struct D3D11_SHADER_RESOURCE_VIEW_DESC {
    DXGI_FORMAT Format;
    D3D11_SRV_DIMENSION ViewDimension;
    union {
        struct { UINT FirstElement, NumElements; } Buffer;
        struct { UINT MostDetailedMip, MipLevels; } Texture2D;
        struct { UINT MostDetailedMip, MipLevels, FirstArraySlice, ArraySize; } Texture2DArray;
    };
};
struct D3D11_UNORDERED_ACCESS_VIEW_DESC {
    DXGI_FORMAT Format;
    D3D11_UAV_DIMENSION ViewDimension;
    union {
        struct { UINT FirstElement, NumElements, Flags; } Buffer;
        struct { UINT MipSlice; } Texture2D;
    };
};
struct D3D11_QUERY_DESC { D3D11_QUERY Query; UINT MiscFlags; };
struct D3D11_QUERY_DATA_TIMESTAMP_DISJOINT { UINT64 Frequency; BOOL Disjoint; };

// ------------------------------------------------------------------------------------------------ D3D11 interfaces
struct ID3D11ClassInstance;
struct ID3D11ClassLinkage;
struct ID3D11Device;
struct ID3D11DeviceContext;
struct ID3D11Resource;

struct ID3D11DeviceChild : IUnknown {
    virtual void GetDevice(ID3D11Device** device) = 0;
protected:
    ~ID3D11DeviceChild() = default;
};
struct ID3D11Resource : ID3D11DeviceChild {
protected:
    ~ID3D11Resource() = default;
};
struct ID3D11Buffer : ID3D11Resource {
    virtual void GetDesc(D3D11_BUFFER_DESC* desc) = 0;
protected:
    ~ID3D11Buffer() = default;
};
struct ID3D11Texture2D : ID3D11Resource {
    virtual void GetDesc(D3D11_TEXTURE2D_DESC* desc) = 0;
protected:
    ~ID3D11Texture2D() = default;
};
struct ID3D11View : ID3D11DeviceChild {
    virtual void GetResource(ID3D11Resource** resource) = 0;
protected:
    ~ID3D11View() = default;
};
struct ID3D11ShaderResourceView : ID3D11View { protected: ~ID3D11ShaderResourceView() = default; };
struct ID3D11RenderTargetView : ID3D11View { protected: ~ID3D11RenderTargetView() = default; };
struct ID3D11DepthStencilView : ID3D11View { protected: ~ID3D11DepthStencilView() = default; };
struct ID3D11UnorderedAccessView : ID3D11View { protected: ~ID3D11UnorderedAccessView() = default; };
struct ID3D11VertexShader : ID3D11DeviceChild { protected: ~ID3D11VertexShader() = default; };
struct ID3D11PixelShader : ID3D11DeviceChild { protected: ~ID3D11PixelShader() = default; };
struct ID3D11ComputeShader : ID3D11DeviceChild { protected: ~ID3D11ComputeShader() = default; };
struct ID3D11InputLayout : ID3D11DeviceChild { protected: ~ID3D11InputLayout() = default; };
struct ID3D11RasterizerState : ID3D11DeviceChild { protected: ~ID3D11RasterizerState() = default; };
struct ID3D11DepthStencilState : ID3D11DeviceChild { protected: ~ID3D11DepthStencilState() = default; };
struct ID3D11BlendState : ID3D11DeviceChild { protected: ~ID3D11BlendState() = default; };
struct ID3D11SamplerState : ID3D11DeviceChild { protected: ~ID3D11SamplerState() = default; };
struct ID3D11Asynchronous : ID3D11DeviceChild { protected: ~ID3D11Asynchronous() = default; };
struct ID3D11Query : ID3D11Asynchronous { protected: ~ID3D11Query() = default; };

struct ID3D11DeviceContext : ID3D11DeviceChild {
    virtual void VSSetConstantBuffers(UINT start, UINT count, ID3D11Buffer* const* buffers) = 0;
    virtual void PSSetConstantBuffers(UINT start, UINT count, ID3D11Buffer* const* buffers) = 0;
    virtual void CSSetConstantBuffers(UINT start, UINT count, ID3D11Buffer* const* buffers) = 0;
    virtual void VSSetShaderResources(UINT start, UINT count, ID3D11ShaderResourceView* const* views) = 0;
    virtual void PSSetShaderResources(UINT start, UINT count, ID3D11ShaderResourceView* const* views) = 0;
    virtual void CSSetShaderResources(UINT start, UINT count, ID3D11ShaderResourceView* const* views) = 0;
    virtual void VSSetSamplers(UINT start, UINT count, ID3D11SamplerState* const* samplers) = 0;
    virtual void PSSetSamplers(UINT start, UINT count, ID3D11SamplerState* const* samplers) = 0;
    virtual void VSSetShader(ID3D11VertexShader* shader, ID3D11ClassInstance* const*, UINT) = 0;
    virtual void PSSetShader(ID3D11PixelShader* shader, ID3D11ClassInstance* const*, UINT) = 0;
    virtual void CSSetShader(ID3D11ComputeShader* shader, ID3D11ClassInstance* const*, UINT) = 0;
    virtual void CSSetUnorderedAccessViews(UINT start, UINT count, ID3D11UnorderedAccessView* const* views, const UINT* initialCounts) = 0;
    virtual void IASetInputLayout(ID3D11InputLayout* layout) = 0;
    virtual void IASetVertexBuffers(UINT start, UINT count, ID3D11Buffer* const* buffers, const UINT* strides, const UINT* offsets) = 0;
    virtual void IASetIndexBuffer(ID3D11Buffer* buffer, DXGI_FORMAT format, UINT offset) = 0;
    virtual void IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY topology) = 0;
    virtual void RSSetState(ID3D11RasterizerState* state) = 0;
    virtual void RSSetViewports(UINT count, const D3D11_VIEWPORT* viewports) = 0;
    virtual void RSSetScissorRects(UINT count, const D3D11_RECT* rects) = 0;
    virtual void OMSetRenderTargets(UINT count, ID3D11RenderTargetView* const* rtvs, ID3D11DepthStencilView* dsv) = 0;
    virtual void OMSetBlendState(ID3D11BlendState* state, const FLOAT blendFactor[4], UINT sampleMask) = 0;
    virtual void OMSetDepthStencilState(ID3D11DepthStencilState* state, UINT stencilRef) = 0;
    virtual void ClearRenderTargetView(ID3D11RenderTargetView* rtv, const FLOAT color[4]) = 0;
    virtual void ClearDepthStencilView(ID3D11DepthStencilView* dsv, UINT flags, FLOAT depth, UINT8 stencil) = 0;
    virtual void Draw(UINT vertexCount, UINT startVertex) = 0;
    virtual void DrawIndexed(UINT indexCount, UINT startIndex, INT baseVertex) = 0;
    virtual void DrawIndexedInstanced(UINT indexCountPerInstance, UINT instanceCount, UINT startIndex, INT baseVertex, UINT startInstance) = 0;
    virtual void Dispatch(UINT x, UINT y, UINT z) = 0;
    virtual HRESULT Map(ID3D11Resource* resource, UINT subresource, D3D11_MAP type, UINT flags, D3D11_MAPPED_SUBRESOURCE* mapped) = 0;
    virtual void Unmap(ID3D11Resource* resource, UINT subresource) = 0;
    virtual void UpdateSubresource(ID3D11Resource* dst, UINT subresource, const D3D11_BOX* box, const void* data, UINT rowPitch, UINT depthPitch) = 0;
    virtual void CopyResource(ID3D11Resource* dst, ID3D11Resource* src) = 0;
    virtual void GenerateMips(ID3D11ShaderResourceView* srv) = 0;
    virtual void Begin(ID3D11Asynchronous* async) = 0;
    virtual void End(ID3D11Asynchronous* async) = 0;
    virtual HRESULT GetData(ID3D11Asynchronous* async, void* data, UINT size, UINT flags) = 0;
    virtual void ClearState() = 0;
    virtual void Flush() = 0;
protected:
    ~ID3D11DeviceContext() = default;
};

struct ID3D11Device : IUnknown {
    virtual HRESULT CreateBuffer(const D3D11_BUFFER_DESC* desc, const D3D11_SUBRESOURCE_DATA* init, ID3D11Buffer** out) = 0;
    virtual HRESULT CreateTexture2D(const D3D11_TEXTURE2D_DESC* desc, const D3D11_SUBRESOURCE_DATA* init, ID3D11Texture2D** out) = 0;
    virtual HRESULT CreateShaderResourceView(ID3D11Resource* resource, const D3D11_SHADER_RESOURCE_VIEW_DESC* desc, ID3D11ShaderResourceView** out) = 0;
    virtual HRESULT CreateUnorderedAccessView(ID3D11Resource* resource, const D3D11_UNORDERED_ACCESS_VIEW_DESC* desc, ID3D11UnorderedAccessView** out) = 0;
    virtual HRESULT CreateRenderTargetView(ID3D11Resource* resource, const D3D11_RENDER_TARGET_VIEW_DESC* desc, ID3D11RenderTargetView** out) = 0;
    virtual HRESULT CreateDepthStencilView(ID3D11Resource* resource, const D3D11_DEPTH_STENCIL_VIEW_DESC* desc, ID3D11DepthStencilView** out) = 0;
    virtual HRESULT CreateInputLayout(const D3D11_INPUT_ELEMENT_DESC* elements, UINT count, const void* bytecode, SIZE_T size, ID3D11InputLayout** out) = 0;
    virtual HRESULT CreateVertexShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage* linkage, ID3D11VertexShader** out) = 0;
    virtual HRESULT CreatePixelShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage* linkage, ID3D11PixelShader** out) = 0;
    virtual HRESULT CreateComputeShader(const void* bytecode, SIZE_T size, ID3D11ClassLinkage* linkage, ID3D11ComputeShader** out) = 0;
    virtual HRESULT CreateRasterizerState(const D3D11_RASTERIZER_DESC* desc, ID3D11RasterizerState** out) = 0;
    virtual HRESULT CreateDepthStencilState(const D3D11_DEPTH_STENCIL_DESC* desc, ID3D11DepthStencilState** out) = 0;
    virtual HRESULT CreateBlendState(const D3D11_BLEND_DESC* desc, ID3D11BlendState** out) = 0;
    virtual HRESULT CreateSamplerState(const D3D11_SAMPLER_DESC* desc, ID3D11SamplerState** out) = 0;
    virtual HRESULT CreateQuery(const D3D11_QUERY_DESC* desc, ID3D11Query** out) = 0;
protected:
    ~ID3D11Device() = default;
};

struct ID3DUserDefinedAnnotation : IUnknown {
    virtual int BeginEvent(LPCWSTR name) = 0;
    virtual int EndEvent() = 0;
protected:
    ~ID3DUserDefinedAnnotation() = default;
};

// DXGI.
struct IDXGIObject : IUnknown {
    virtual HRESULT GetParent(REFIID iid, void** parent) = 0;
protected:
    ~IDXGIObject() = default;
};
struct IDXGIAdapter : IDXGIObject {
    virtual HRESULT GetDesc(DXGI_ADAPTER_DESC* desc) = 0;
protected:
    ~IDXGIAdapter() = default;
};
struct IDXGIAdapter1 : IDXGIAdapter { protected: ~IDXGIAdapter1() = default; };
struct IDXGIAdapter3 : IDXGIAdapter1 {
    virtual HRESULT QueryVideoMemoryInfo(UINT nodeIndex, DXGI_MEMORY_SEGMENT_GROUP group, DXGI_QUERY_VIDEO_MEMORY_INFO* info) = 0;
protected:
    ~IDXGIAdapter3() = default;
};
struct IDXGIDevice : IDXGIObject {
    virtual HRESULT GetAdapter(IDXGIAdapter** adapter) = 0;
protected:
    ~IDXGIDevice() = default;
};
struct IDXGISwapChain1 : IDXGIObject {
    virtual HRESULT Present(UINT syncInterval, UINT flags) = 0;
    virtual HRESULT GetBuffer(UINT buffer, REFIID iid, void** surface) = 0;
    virtual HRESULT ResizeBuffers(UINT bufferCount, UINT width, UINT height, DXGI_FORMAT format, UINT flags) = 0;
protected:
    ~IDXGISwapChain1() = default;
};
struct IDXGIFactory : IDXGIObject {
    virtual HRESULT MakeWindowAssociation(HWND window, UINT flags) = 0;
protected:
    ~IDXGIFactory() = default;
};
struct IDXGIFactory1 : IDXGIFactory { protected: ~IDXGIFactory1() = default; };
struct IDXGIFactory2 : IDXGIFactory1 {
    virtual HRESULT CreateSwapChainForHwnd(IUnknown* device, HWND window, const DXGI_SWAP_CHAIN_DESC1* desc, const void* fullscreenDesc,
                                           void* restrictToOutput, IDXGISwapChain1** swapChain) = 0;
protected:
    ~IDXGIFactory2() = default;
};
struct IDXGIFactory5 : IDXGIFactory2 {
    virtual HRESULT CheckFeatureSupport(DXGI_FEATURE feature, void* data, UINT size) = 0;
protected:
    ~IDXGIFactory5() = default;
};
struct IDXGIFactory6 : IDXGIFactory5 {
    virtual HRESULT EnumAdapterByGpuPreference(UINT adapter, DXGI_GPU_PREFERENCE preference, REFIID iid, void** out) = 0;
protected:
    ~IDXGIFactory6() = default;
};

// Entry points.
HRESULT CreateDXGIFactory1(REFIID iid, void** factory);
HRESULT D3D11CreateDevice(IDXGIAdapter* adapter, D3D_DRIVER_TYPE driverType, void* software, UINT flags, const D3D_FEATURE_LEVEL* levels,
                          UINT levelCount, UINT sdkVersion, ID3D11Device** device, D3D_FEATURE_LEVEL* featureLevel, ID3D11DeviceContext** context);

// ------------------------------------------------------------------------------------------------ shader compiler
struct ID3D10Blob : IUnknown {
    virtual void* GetBufferPointer() = 0;
    virtual SIZE_T GetBufferSize() = 0;
protected:
    ~ID3D10Blob() = default;
};
typedef ID3D10Blob ID3DBlob;

enum D3D_INCLUDE_TYPE { D3D_INCLUDE_LOCAL = 0, D3D_INCLUDE_SYSTEM = 1 };
struct ID3DInclude {
    virtual HRESULT Open(D3D_INCLUDE_TYPE type, LPCSTR fileName, LPCVOID parentData, LPCVOID* data, UINT* bytes) = 0;
    virtual HRESULT Close(LPCVOID data) = 0;
};
struct D3D_SHADER_MACRO { LPCSTR Name; LPCSTR Definition; };

#define D3DCOMPILE_ENABLE_STRICTNESS (1 << 11)
#define D3DCOMPILE_OPTIMIZATION_LEVEL3 (1 << 15)
#define D3D_COMPILER_VERSION 7001   // keys the shader cache: bump when the DXC options or the binding scheme change

HRESULT D3DCompile(LPCVOID source, SIZE_T size, LPCSTR sourceName, const D3D_SHADER_MACRO* defines, ID3DInclude* include, LPCSTR entry,
                   LPCSTR target, UINT flags1, UINT flags2, ID3DBlob** code, ID3DBlob** errors);
HRESULT D3DPreprocess(LPCVOID source, SIZE_T size, LPCSTR sourceName, const D3D_SHADER_MACRO* defines, ID3DInclude* include,
                      ID3DBlob** code, ID3DBlob** errors);
HRESULT D3DCreateBlob(SIZE_T size, ID3DBlob** blob);

// Reflection (only what the compute-shader path reads).
enum D3D_SHADER_INPUT_TYPE {
    D3D_SIT_CBUFFER = 0, D3D_SIT_TBUFFER = 1, D3D_SIT_TEXTURE = 2, D3D_SIT_SAMPLER = 3, D3D_SIT_UAV_RWTYPED = 4, D3D_SIT_STRUCTURED = 5,
    D3D_SIT_UAV_RWSTRUCTURED = 6, D3D_SIT_BYTEADDRESS = 7, D3D_SIT_UAV_RWBYTEADDRESS = 8, D3D_SIT_UAV_APPEND_STRUCTURED = 9,
    D3D_SIT_UAV_CONSUME_STRUCTURED = 10
};
struct D3D11_SHADER_DESC { UINT ConstantBuffers; UINT BoundResources; };
struct D3D11_SHADER_INPUT_BIND_DESC { LPCSTR Name; D3D_SHADER_INPUT_TYPE Type; UINT BindPoint; UINT BindCount; };
struct D3D11_SHADER_BUFFER_DESC { LPCSTR Name; UINT Variables; UINT Size; };
struct D3D11_SHADER_VARIABLE_DESC { LPCSTR Name; UINT StartOffset; UINT Size; };

struct ID3D11ShaderReflectionVariable {
    virtual HRESULT GetDesc(D3D11_SHADER_VARIABLE_DESC* desc) = 0;
};
struct ID3D11ShaderReflectionConstantBuffer {
    virtual HRESULT GetDesc(D3D11_SHADER_BUFFER_DESC* desc) = 0;
    virtual ID3D11ShaderReflectionVariable* GetVariableByIndex(UINT index) = 0;
};
struct ID3D11ShaderReflection : IUnknown {
    virtual HRESULT GetDesc(D3D11_SHADER_DESC* desc) = 0;
    virtual HRESULT GetResourceBindingDesc(UINT index, D3D11_SHADER_INPUT_BIND_DESC* desc) = 0;
    virtual ID3D11ShaderReflectionConstantBuffer* GetConstantBufferByName(LPCSTR name) = 0;
    virtual UINT GetThreadGroupSize(UINT* x, UINT* y, UINT* z) = 0;
protected:
    ~ID3D11ShaderReflection() = default;
};
HRESULT D3DReflect(LPCVOID bytecode, SIZE_T size, REFIID iid, void** reflector);

PRISM_SHIM_IID(ID3D11Device, 1)
PRISM_SHIM_IID(ID3D11DeviceContext, 2)
PRISM_SHIM_IID(ID3D11Texture2D, 3)
PRISM_SHIM_IID(ID3D11Buffer, 4)
PRISM_SHIM_IID(IDXGIDevice, 5)
PRISM_SHIM_IID(IDXGIAdapter, 6)
PRISM_SHIM_IID(IDXGIAdapter1, 7)
PRISM_SHIM_IID(IDXGIAdapter3, 8)
PRISM_SHIM_IID(IDXGIFactory, 9)
PRISM_SHIM_IID(IDXGIFactory1, 10)
PRISM_SHIM_IID(IDXGIFactory2, 11)
PRISM_SHIM_IID(IDXGIFactory5, 12)
PRISM_SHIM_IID(IDXGIFactory6, 13)
PRISM_SHIM_IID(IDXGISwapChain1, 14)
PRISM_SHIM_IID(ID3DUserDefinedAnnotation, 15)
PRISM_SHIM_IID(ID3D11ShaderReflection, 16)
PRISM_SHIM_IID(IUnknown, 17)
PRISM_SHIM_IID(ID3D11Resource, 18)
