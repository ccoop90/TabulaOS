// The part of Android's platform header android/binder_stability.h that the generated interface code uses.
// The NDK leaves the header out; the functions are in the phone's own libbinder_ndk.so.
//
// A camera interface is declared as usable between Android's system and vendor halves. Each object of ours
// that the camera service calls back (the device callback, the provider callback) must carry that mark,
// or the vendor half refuses to call it. Our programs count as the system half: they run with the system's
// libraries, so their own calls need no flag.
#pragma once
#include <android/binder_ibinder.h>

__BEGIN_DECLS
enum { FLAG_PRIVATE_LOCAL = 0 };
void AIBinder_markSystemStability(AIBinder *binder);
void AIBinder_markVintfStability(AIBinder *binder);
static inline void AIBinder_markCompilationUnitStability(AIBinder *binder) { AIBinder_markSystemStability(binder); }
__END_DECLS
