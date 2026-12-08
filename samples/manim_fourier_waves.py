from manim import *
import numpy as np


class FourierEpicyclesWallpaper(Scene):
    """
    Seamless looping Manim wallpaper: glowing parametric Lissajous & harmonic wave curves
    on a deep obsidian background, designed for low-bitrate H.264 / D3D11VA playback.
    Render with:
      python tools/lumina_manim.py render samples/manim_fourier_waves.py FourierEpicyclesWallpaper --quality high --apply
    """

    def construct(self):
        self.camera.background_color = "#080B14"

        t_tracker = ValueTracker(0.0)

        def make_wave(phase_offset: float, color: str, freq_x: float, freq_y: float):
            return always_redraw(lambda: ParametricFunction(
                lambda u: np.array([
                    5.5 * np.sin(freq_x * u + t_tracker.get_value() + phase_offset),
                    2.8 * np.cos(freq_y * u - 0.5 * t_tracker.get_value()),
                    0.0,
                ]),
                t_range=[0, TAU, 0.03],
                color=color,
                stroke_width=3.0,
                stroke_opacity=0.85,
            ))

        curve1 = make_wave(0.0, "#38BDF8", 3.0, 2.0)
        curve2 = make_wave(PI / 3.0, "#A855F7", 4.0, 3.0)
        curve3 = make_wave(2.0 * PI / 3.0, "#22D3EE", 2.0, 5.0)

        self.add(curve1, curve2, curve3)
        self.play(
            t_tracker.animate.set_value(TAU),
            run_time=10.0,
            rate_func=linear,
        )
