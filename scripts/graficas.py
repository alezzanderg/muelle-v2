"""Draws the before/after charts in docs/graficas/ (SVG, shown on GitHub).

Each chart is three small multiples, one per measure, each on its own scale:
milliseconds, allocations and megabytes never share an axis. Bars start at
zero, carry their value and their name (identity is never color alone), and
the colors follow the system's light or dark scheme.

Run: python scripts/graficas.py
"""

from pathlib import Path

WIDTH, HEIGHT = 960, 400
PANEL_TOP, BASELINE = 150, 320
BAR, BAR_GAP = 72, 18

STYLE = """
  .surface { fill: #ffffff; }
  .primary { fill: #191919; }
  .secondary { fill: #666666; }
  .axis { stroke: #d9d9d9; }
  .before { fill: #f47230; }
  .after { fill: #257de0; }
  @media (prefers-color-scheme: dark) {
    .surface { fill: #0d1117; }
    .primary { fill: #efefef; }
    .secondary { fill: #9c9c9c; }
    .axis { stroke: #3a3f47; }
    .before { fill: #e76624; }
    .after { fill: #338ced; }
  }
  text { font-family: system-ui, -apple-system, 'Segoe UI', sans-serif; }
"""


def bar(x, value, scale, role):
    """A bar from the baseline, its top corners rounded 4 px (at least 2 px
    tall, so a tiny value still shows)."""
    height = max(2.0, value * scale)
    top = BASELINE - height
    r = min(4.0, height / 2, BAR / 2)
    return (
        f'<path class="{role}" d="M{x},{BASELINE} V{top + r:.1f} '
        f"Q{x},{top:.1f} {x + r},{top:.1f} H{x + BAR - r} "
        f'Q{x + BAR},{top:.1f} {x + BAR},{top + r:.1f} V{BASELINE} Z"/>'
    ), top


def panel(index, title, before, after, labels, verdict):
    left = 20 + index * 310
    center = left + 150
    scale = (BASELINE - PANEL_TOP - 24) / max(before, after)
    parts = [
        f'<text class="primary" x="{center}" y="{PANEL_TOP - 40}" text-anchor="middle" '
        f'font-size="14" font-weight="600">{title[0]}</text>',
        f'<text class="secondary" x="{center}" y="{PANEL_TOP - 22}" text-anchor="middle" '
        f'font-size="12">{title[1]}</text>',
        f'<line class="axis" x1="{left + 20}" x2="{left + 280}" y1="{BASELINE}" '
        f'y2="{BASELINE}" stroke-width="1"/>',
    ]
    for offset, value, label, role, name in (
        (-BAR - BAR_GAP / 2, before, labels[0], "before", "Antes"),
        (BAR_GAP / 2, after, labels[1], "after", "Después"),
    ):
        x = center + offset
        shape, top = bar(x, value, scale, role)
        parts.append(shape)
        parts.append(
            f'<text class="primary" x="{x + BAR / 2}" y="{top - 8:.1f}" '
            f'text-anchor="middle" font-size="13" font-weight="600">{label}</text>'
        )
        parts.append(
            f'<text class="secondary" x="{x + BAR / 2}" y="{BASELINE + 18}" '
            f'text-anchor="middle" font-size="12">{name}</text>'
        )
    parts.append(
        f'<text class="primary" x="{center}" y="{BASELINE + 50}" text-anchor="middle" '
        f'font-size="14" font-weight="700">{verdict}</text>'
    )
    return "\n  ".join(parts)


def chart(title, subtitle, description, panels):
    legend_x = WIDTH - 200
    body = "\n  ".join(panel(i, *p) for i, p in enumerate(panels))
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}" role="img" aria-labelledby="t d">
  <title id="t">{title}</title>
  <desc id="d">{description}</desc>
  <style>{STYLE}</style>
  <rect class="surface" width="{WIDTH}" height="{HEIGHT}" rx="12"/>
  <text class="primary" x="28" y="38" font-size="20" font-weight="700">{title}</text>
  <text class="secondary" x="28" y="62" font-size="13">{subtitle}</text>
  <rect class="before" x="{legend_x}" y="26" width="12" height="12" rx="2"/>
  <text class="primary" x="{legend_x + 18}" y="37" font-size="13">Antes</text>
  <rect class="after" x="{legend_x + 80}" y="26" width="12" height="12" rx="2"/>
  <text class="primary" x="{legend_x + 98}" y="37" font-size="13">Después</text>
  {body}
</svg>
"""


PERFORMANCE = chart(
    "Rendimiento de la barra superior",
    "Mediana medida con el canal de pruebas · versión de pruebas (debug) · menos es mejor",
    "Actualizar la barra: 23,2 ms antes, 86 µs después. Redibujo completo: "
    "26,8 ms antes, 3,3 ms después. Asignaciones por actualización: 1887 antes, 10 después.",
    [
        (("Actualizar la barra", "cambio de ventana, volumen, música"),
         23.166, 0.086, ("23,2 ms", "0,09 ms"), "≈270× más rápido"),
        (("Redibujo completo", "la barra entera desde cero"),
         26.767, 3.307, ("26,8 ms", "3,3 ms"), "8× más rápido"),
        (("Asignaciones de memoria", "por cada actualización"),
         1887, 10, ("1 887", "10"), "189× menos"),
    ],
)

MEMORY = chart(
    "Uso de memoria RAM del dock",
    "Medido con las métricas de memoria · versión de pruebas (debug) · menos es mejor",
    "RAM privada en reposo: 39,6 MB antes, 33,2 MB después. Iconos del dock en memoria: "
    "4,0 MB antes, 0,56 MB después. Iconos tras usar el Launchpad: 4,9 MB antes, 0,56 MB después.",
    [
        (("RAM privada en reposo", "todo el proceso del dock"),
         39.6, 33.2, ("39,6 MB", "33,2 MB"), "−16 %"),
        (("Iconos del dock", "16 iconos en memoria"),
         4.0, 0.5625, ("4,0 MB", "0,56 MB"), "7× menos"),
        (("Iconos tras el Launchpad", "30 s después de cerrarlo"),
         4.93, 0.5625, ("4,9 MB", "0,56 MB"), "9× menos"),
    ],
)

if __name__ == "__main__":
    folder = Path(__file__).resolve().parent.parent / "docs" / "graficas"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "rendimiento.svg").write_text(PERFORMANCE, encoding="utf-8")
    (folder / "memoria.svg").write_text(MEMORY, encoding="utf-8")
    print("docs/graficas/rendimiento.svg y memoria.svg")
