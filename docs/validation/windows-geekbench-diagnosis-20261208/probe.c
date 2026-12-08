/* Diagnostic only: identical scalar arithmetic and page loops on both hosts. */
typedef unsigned long long u64;
typedef unsigned long usize;
typedef unsigned char u8;
#if defined(_WIN32)
#define DLL __declspec(dllimport)
DLL void* __stdcall VirtualAlloc(void*,u64,unsigned long,unsigned long);
DLL int __stdcall VirtualFree(void*,u64,unsigned long);
DLL int __stdcall QueryPerformanceCounter(long long*);
DLL int __stdcall QueryPerformanceFrequency(long long*);
DLL void* __stdcall GetStdHandle(unsigned long);
DLL int __stdcall WriteFile(void*,const void*,unsigned long,unsigned long*,void*);
DLL void __stdcall ExitProcess(unsigned long);
DLL void* __stdcall GetModuleHandleA(const char*);
DLL void* __stdcall GetProcAddress(void*,const char*);
DLL void* __stdcall CreateFileA(const char*,unsigned long,unsigned long,void*,unsigned long,unsigned long,void*);
DLL int __stdcall ReadFile(void*,void*,unsigned long,unsigned long*,void*);
DLL int __stdcall CloseHandle(void*);
typedef long (__stdcall *query_fn)(void*,unsigned long,void*,unsigned long,unsigned long*);
static query_fn query_process;
static long long frequency;
static u64 now(void){long long v;QueryPerformanceCounter(&v);return (v/frequency)*1000000000ULL+(v%frequency)*1000000000ULL/frequency;}
static void output(const char* s,unsigned n){unsigned long done;WriteFile(GetStdHandle((unsigned long)-11),s,n,&done,0);}
static void* allocate(u64 n){return VirtualAlloc(0,n,0x3000,4);}
static long release(void* p,u64 n){(void)n;return !VirtualFree(p,0,0x8000);}
static u64 query(void){u64 info[6];return (u64)query_process((void*)-1,0,info,sizeof(info),0);}
static long long open_input(void){return (long long)CreateFileA("target/windows-geekbench-20261208/windows/geekbench-workload.plar",0x80000000,1,0,3,0x80,0);}
static long read_input(long long h,void* p,unsigned n){unsigned long done;return ReadFile((void*)h,p,n,&done,0)?(long)done:-1;}
static void close_input(long long h){CloseHandle((void*)h);}
#else
static long call3(long n,long a,long b,long d){long r;__asm__ volatile("syscall":"=a"(r):"a"(n),"D"(a),"S"(b),"d"(d):"rcx","r11","memory");return r;}
static u64 now(void){long t[2];call3(228,1,(long)t,0);return (u64)t[0]*1000000000ULL+t[1];}
static void output(const char* s,unsigned n){call3(1,1,(long)s,n);}
static void* allocate(u64 n){long r;register long r10 __asm__("r10")=0x22;register long r8 __asm__("r8")=-1;register long r9 __asm__("r9")=0;__asm__ volatile("syscall":"=a"(r):"a"(9),"D"(0L),"S"(n),"d"(3L),"r"(r10),"r"(r8),"r"(r9):"rcx","r11","memory");return (void*)r;}
static long release(void* p,u64 n){return call3(11,(long)p,n,0);}
static u64 query(void){return (u64)call3(39,0,0,0);}
static long long open_input(void){return call3(2,(long)"/opt/trames-perf-input-32mib-v1.bin",0,0);}
static long read_input(long long h,void* p,unsigned n){return call3(0,(long)h,(long)p,n);}
static void close_input(long long h){call3(3,(long)h,0,0);}
#endif
static char* number(char* p,u64 v){char buf[24];unsigned n=0;do{buf[n++]=(char)('0'+v%10);v/=10;}while(v);while(n)*p++=buf[--n];return p;}
static void emit(const char* name,u64 bytes,u64 count,u64 ns,u64 checksum){char buf[256];char* p=buf;while(*name)*p++=*name++;*p++=',';p=number(p,bytes);*p++=',';p=number(p,count);*p++=',';p=number(p,ns);*p++=',';p=number(p,checksum);*p++='\n';output(buf,(unsigned)(p-buf));}
__attribute__((noinline)) static u64 compute(u64 count){u64 x=0x123456789abcdefULL;__asm__ volatile("1: imulq $1664525,%0,%0\n\taddq $1013904223,%0\n\txorq $12345,%0\n\tdecq %1\n\tjnz 1b":"+r"(x),"+r"(count)::"cc");return x;}
static u64 touch(volatile u8* p,u64 n,u64 stride){u64 sum=0;for(u64 i=0;i<n;i+=stride){p[i]=(u8)(p[i]+1);sum+=p[i];}return sum;}
int bench_main(void){
#if defined(_WIN32)
 QueryPerformanceFrequency(&frequency);query_process=(query_fn)GetProcAddress(GetModuleHandleA("ntdll.dll"),"NtQueryInformationProcess");
#endif
 const char header[]="phase,bytes,iterations,elapsed_ns,checksum\n";output(header,sizeof(header)-1);
 u64 t=now(),v=compute(200000000);emit("integer_compute",0,200000000,now()-t,v);
 for(unsigned pass=0;pass<2;pass++){
  u64 n=(pass?32ULL:8ULL)*1024*1024;t=now();volatile u8* p=allocate(n);emit("allocate",n,1,now()-t,0);if((u64)p>=0xfffffffffffff000ULL||!p)return 2;
  t=now();v=touch(p,n,4096);emit("touch_first_4k",n,n/4096,now()-t,v);
  t=now();v=touch(p,n,4096);emit("touch_hot_4k",n,n/4096,now()-t,v);
  t=now();v=touch(p,n,64);emit("scan_hot_64",n,n/64,now()-t,v);
  t=now();v=compute(20000000);emit("integer_compute_resident",n,20000000,now()-t,v);
  t=now();v=0;for(unsigned i=0;i<1000;i++)v+=query();
#if defined(_WIN32)
  emit("nt_query_process_resident",n,1000,now()-t,v);
#else
  emit("linux_getpid_resident",n,1000,now()-t,v);
#endif
  long long h=open_input();if(h<0)return 4;t=now();u64 total=0,calls=0;
  while(total<n){long got=read_input(h,(void*)(p+total),(unsigned)(n-total));if(got<=0)return 5;total+=(u64)got;calls++;}
  emit("read_file_resident",n,calls,now()-t,p[0]+p[n-1]);close_input(h);
  if(pass){for(unsigned round=0;round<12;round++){t=now();v=touch(p,n,4096);emit("touch_repeat_4k",n,round,now()-t,v);}}
  t=now();long error=release((void*)p,n);emit("release",n,1,now()-t,(u64)error);if(error)return 3;
 }
 t=now();v=0;for(unsigned i=0;i<2000;i++)v+=query();
#if defined(_WIN32)
 emit("nt_query_process",0,2000,now()-t,v);
#else
 emit("linux_getpid",0,2000,now()-t,v);
#endif
 return 0;
}
#if defined(_WIN32)
void bench_entry(void){ExitProcess((unsigned long)bench_main());}
#else
__asm__(".global _start\n_start:\n xorl %ebp,%ebp\n andq $-16,%rsp\n call bench_main\n movl %eax,%edi\n movl $60,%eax\n syscall\n ud2\n");
#endif
