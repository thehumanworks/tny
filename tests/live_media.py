"""Opt-in, paid end-to-end tests using only synthetic PCM and a two-frame scene."""

import os
import pathlib
import re
import subprocess
import sys
import tempfile


def main(binary):
    key = os.environ.pop("OPENAI_API_KEY", "")
    if not key:
        sys.exit("Set OPENAI_API_KEY for the paid media tests")
    with tempfile.TemporaryDirectory(prefix="tny-media-") as tmp:
        home = pathlib.Path(tmp)
        env = {
            k: v
            for k, v in os.environ.items()
            if k.lower() in ("path", "https_proxy", "no_proxy", "ssl_cert_file", "lang")
        }
        env["HOME"] = tmp

        def make(*args):
            subprocess.run(args, env=env, cwd=tmp, check=True, timeout=25)

        ffmpeg = ("ffmpeg", "-loglevel", "error", "-nostdin")

        def speak(phrase, name):
            make("espeak-ng", "-v", "en-us", "-s", "142", "-w", f"{name}.wav", phrase)
            make(
                *ffmpeg,
                "-i",
                f"{name}.wav",
                "-ar",
                "24000",
                "-ac",
                "1",
                "-f",
                "s16le",
                f"{name}.pcm",
            )
            return (home / f"{name}.pcm").read_bytes()

        phrase = speak("Please say only, violet umbrella.", "a")
        make(
            *ffmpeg,
            "-f",
            "lavfi",
            "-i",
            "color=c=red:d=1:s=320x240:r=6",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:d=1:s=320x240:r=6",
            "-filter_complex",
            "[0][1]concat=n=2:v=1:a=0",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "b.mp4",
        )

        def run(*args, audio=b""):
            result = subprocess.run(
                [
                    binary,
                    "--ephemeral",
                    "--permission-mode",
                    "ask",
                    "--max-steps",
                    "1",
                    *args,
                ],
                env=dict(env, OPENAI_API_KEY=key),
                cwd=tmp,
                input=audio,
                capture_output=True,
                check=False,
                timeout=140,
            )
            if result.returncode:
                error = result.stderr.decode(errors="replace").replace(
                    key, "[redacted]"
                )
                sys.exit(error[:500])
            return result.stdout, result.stderr.decode(errors="replace").lower()

        pcm, transcript = run("voice", "--pcm", audio=phrase)
        assert len(pcm) > 4800 and len(pcm) % 2 == 0 and any(pcm)
        assert re.search(r"‹ .*violet umbrella", transcript)
        assert "tok/s" in transcript and "cache" in transcript
        print(
            f"ok · Realtime returned {len(pcm) / 48000:.2f}s of speech and the requested phrase"
        )
        answer, stats = run(
            "ask",
            "--model",
            "gpt-6.3-astra",
            "--attach",
            "a.wav",
            "--attach",
            "b.mp4",
            "In one English sentence, report the video colors in order and the two words the speaker asks you to say. Do not use the terminal.",
        )
        answer = answer.decode().lower()
        assert (
            re.search(r"\bred\b.*\bblue\b", answer, re.DOTALL)
            and "violet umbrella" in answer
        )
        assert "tok/s" in stats and "cache" in stats
        print("ok · Astra understood the audio and the time order of the video")

        question = speak(
            "Please ask the coding agent to inspect the attached video. Say the two colors in order. Only the two colors.",
            "question",
        )
        pcm, transcript = run("voice", "--pcm", "--attach", "b.mp4", audio=question)
        assert len(pcm) > 4800 and len(pcm) % 2 == 0 and any(pcm)
        assert "agent ·" in transcript and transcript.count("voice ·") >= 2
        assert re.search(r"‹.*\bred\b.*\bblue\b", transcript)
        print("ok · Realtime handed the video to Astra and spoke the colors in order")


if __name__ == "__main__":
    main(pathlib.Path(sys.argv[1]).resolve())
