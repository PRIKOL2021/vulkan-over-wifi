/* 720p NVIDIA hardware decode for one frame per packet.
 * Built against the public nv-codec-headers ABI. Driver DLLs can only load
 * from the system directory. No external video framework is installed.
 */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <ffnvcodec/dynlink_cuda.h>
#include <ffnvcodec/dynlink_cuviddec.h>
#include <ffnvcodec/dynlink_nvcuvid.h>

typedef CUresult CUDAAPI tcuMemHostAlloc(void **ptr, size_t size, unsigned int flags);
typedef CUresult CUDAAPI tcuMemFreeHost(void *ptr);
enum { W = 1280, H = 720, MAX_PITCH = 4096, SURFACES = 10 };

#define DRIVER(X) X(cuInit) X(cuDeviceGet) X(cuDeviceGetName) X(cuCtxCreate_v2) \
    X(cuCtxDestroy_v2) X(cuMemHostAlloc) X(cuMemFreeHost) X(cuMemcpyDtoH_v2)
#define DECODER(X) X(cuvidCreateDecoder) X(cuvidDestroyDecoder) X(cuvidDecodePicture) \
    X(cuvidMapVideoFrame64) X(cuvidUnmapVideoFrame64) X(cuvidCreateVideoParser) \
    X(cuvidParseVideoData) X(cuvidDestroyVideoParser) X(cuvidGetDecoderCaps)
#define DECLARE(name) t##name *name;
typedef struct Video {
    HMODULE cuda, cuvid;
    DRIVER(DECLARE)
    DECODER(DECLARE)
    CUcontext context;
    CUvideoparser parser;
    CUvideodecoder decoder;
    cudaVideoCodec codec;
    void *host;
    unsigned int pitch, coded_height;
    int seen, decoded;
} Video;

static int CUDAAPI sequence(void *opaque, CUVIDEOFORMAT *fmt) {
    Video *v = opaque;
    if (!fmt || fmt->codec != v->codec || fmt->coded_width != W ||
        fmt->coded_height < H || fmt->coded_height > 768 ||
        fmt->display_area.left || fmt->display_area.top ||
        fmt->display_area.right != W || fmt->display_area.bottom != H ||
        !fmt->progressive_sequence || fmt->chroma_format != cudaVideoChromaFormat_420 ||
        fmt->bit_depth_luma_minus8 || fmt->bit_depth_chroma_minus8 ||
        fmt->min_num_decode_surfaces > SURFACES) return 0;
    if (v->decoder) return v->coded_height == fmt->coded_height ? SURFACES : 0;
    CUVIDDECODECREATEINFO info = {0};
    v->coded_height = fmt->coded_height;
    info.ulWidth = W;
    info.ulHeight = v->coded_height;
    info.ulNumDecodeSurfaces = SURFACES;
    info.CodecType = v->codec;
    info.ChromaFormat = cudaVideoChromaFormat_420;
    info.ulCreationFlags = cudaVideoCreate_PreferCUVID;
    info.display_area.right = W;
    info.display_area.bottom = H;
    info.OutputFormat = cudaVideoSurfaceFormat_NV12;
    info.DeinterlaceMode = cudaVideoDeinterlaceMode_Weave;
    info.ulTargetWidth = W;
    info.ulTargetHeight = H;
    info.ulNumOutputSurfaces = 1;
    return v->cuvidCreateDecoder(&v->decoder, &info) == CUDA_SUCCESS ? SURFACES : 0;
}

static int CUDAAPI decode(void *opaque, CUVIDPICPARAMS *pic) {
    Video *v = opaque;
    if (!v->decoder || v->decoded || !pic) return 0;
    v->decoded = v->cuvidDecodePicture(v->decoder, pic) == CUDA_SUCCESS;
    return v->decoded;
}

static int CUDAAPI display(void *opaque, CUVIDPARSERDISPINFO *pic) {
    Video *v = opaque;
    if (!v->decoder || !v->decoded || v->seen || !pic || !pic->progressive_frame) return 0;
    CUVIDPROCPARAMS params = {0};
    params.progressive_frame = 1;
    params.unpaired_field = 1;
    unsigned long long device = 0;
    unsigned pitch = 0;
    if (v->cuvidMapVideoFrame64(v->decoder, pic->picture_index, &device, &pitch, &params) != CUDA_SUCCESS)
        return 0;
    int ok = pitch >= W && pitch <= MAX_PITCH &&
        v->cuMemcpyDtoH_v2(v->host, device, (size_t)pitch*H*3/2) == CUDA_SUCCESS;
    if (v->cuvidUnmapVideoFrame64(v->decoder, device) != CUDA_SUCCESS || !ok) return 0;
    v->pitch = pitch;
    v->seen = 1;
    return 1;
}

void nv_close(Video *v) {
    if (!v) return;
    if (v->parser) v->cuvidDestroyVideoParser(v->parser);
    if (v->decoder) v->cuvidDestroyDecoder(v->decoder);
    if (v->host) v->cuMemFreeHost(v->host);
    if (v->context) v->cuCtxDestroy_v2(v->context);
    if (v->cuvid) FreeLibrary(v->cuvid);
    if (v->cuda) FreeLibrary(v->cuda);
    free(v);
}

#define LOAD(lib, name) do { FARPROC fn_ = GetProcAddress(lib, #name); if (!fn_) goto fail; \
    memcpy(&v->name, &fn_, sizeof(fn_)); } while (0)
#define LOAD_CUDA(name) LOAD(v->cuda,name);
#define LOAD_NV(name) LOAD(v->cuvid,name);
Video *nv_open(int codec) {
    if (codec != 1 && codec != 2) return NULL;
    Video *v = calloc(1,sizeof(Video));
    if (!v) return NULL;
    v->cuda = LoadLibraryExW(L"nvcuda.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    v->cuvid = LoadLibraryExW(L"nvcuvid.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!v->cuda || !v->cuvid) goto fail;
    DRIVER(LOAD_CUDA)
    DECODER(LOAD_NV)
    CUdevice dev;
    char name[256] = {0};
    if (v->cuInit(0) || v->cuDeviceGet(&dev,0) || v->cuDeviceGetName(name,255,dev) ||
        !strstr(name, "GTX 1050 Ti") ||
        v->cuCtxCreate_v2(&v->context,CU_CTX_SCHED_BLOCKING_SYNC,dev)) goto fail;
    v->codec = codec == 1 ? cudaVideoCodec_H264 : cudaVideoCodec_HEVC;
    CUVIDDECODECAPS caps = {0};
    caps.eCodecType = v->codec;
    caps.eChromaFormat = cudaVideoChromaFormat_420;
    if (v->cuvidGetDecoderCaps(&caps) || !caps.bIsSupported || caps.nMaxWidth < W || caps.nMaxHeight < H ||
        v->cuMemHostAlloc(&v->host, MAX_PITCH*H*3/2, 0)) goto fail;
    CUVIDPARSERPARAMS p = {0};
    p.CodecType = v->codec;
    p.ulMaxNumDecodeSurfaces = SURFACES;
    p.ulMaxDisplayDelay = 0;
    p.pUserData = v;
    p.pfnSequenceCallback = sequence;
    p.pfnDecodePicture = decode;
    p.pfnDisplayPicture = display;
    if (v->cuvidCreateVideoParser(&v->parser,&p)) goto fail;
    return v;
fail:
    nv_close(v);
    return NULL;
}

const unsigned char *nv_frame(Video *v, const unsigned char *data, unsigned size, unsigned *pitch) {
    if (!v || !data || !size || size > 8388608) return NULL;
    CUVIDSOURCEDATAPACKET packet = {0};
    packet.flags = CUVID_PKT_ENDOFPICTURE;
    packet.payload = data;
    packet.payload_size = size;
    v->seen = v->decoded = 0;
    if (v->cuvidParseVideoData(v->parser, &packet) || !v->seen || !v->decoded) return NULL;
    *pitch = v->pitch;
    return v->host;
}
