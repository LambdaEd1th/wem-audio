# Synthetic silence

These files were generated from silence with FFmpeg. The two M4A files have a
trailing movie index. Tests move the index or add gapless metadata in memory.

```sh
ffmpeg -f lavfi -i anullsrc=r=48000:cl=stereo -t 0.251 -c:a aac silence.m4a
ffmpeg -f lavfi -i anullsrc=r=48000:cl=stereo -t 0.251 -c:a alac silence-alac.m4a
ffmpeg -f lavfi -i anullsrc=r=48000:cl=stereo -t 0.251 -c:a aac -f adts silence.aac
```

The Ogg sample uses the same silent source and one loop.

```sh
ffmpeg -f lavfi -i anullsrc=r=48000:cl=stereo -t 0.251 -c:a vorbis -strict experimental -metadata LoopStart=240 -metadata LoopEnd=4800 silence-loop.ogg
```
