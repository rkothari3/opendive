# Art prompts

Model: `gemini-nano-banana-3` (Nano Banana 3), `generateContent` with `responseModalities: ["IMAGE"]` and `imageSize: "2K"`. Generated December 2026, six images. The same prompt gives a similar picture, not the same one.

Each dark version is an edit of its light one, so both line up exactly. The two drafts used as input were generated for this project and are not in the repo.

After generating, make the magenta transparent. For each pixel the share of magenta is `min(red, blue) - green`, which is never above zero in our blue palette. Subtract that share, use the rest as alpha, then cap red at green to clear the fringe. Crop, and save as AVIF at quality 55. Crops are fractions of the image: left, top, right, bottom. The phone crops zoom in on the person.

The sky, sun, app windows, cursor and flight path are not generated. They are CSS and SVG in `site/`.

## Sunrise (light)

- Files in `site/art/`: `rest-light-{1440,2400}, rest-near-light-{800,1200}`
- Ratio: 21:9
- Crop: 0, 0.36, 1, 1; phone 0.375, 0.36, 0.815, 1
- Input image: draft: person in a deck chair under app windows

> Redraw the person and landscape from this draft as a finished, very wide editorial illustration. Same style: crisp dark navy ink outlines (#151e37), flat cobalt (#2256bb) and slate-blue fills, pale ice-blue skin, a little fine hatching, printed look, no gradients. Scene: a low grassy hill runs across the full width along the bottom third, with one lighter, more distant blue hill behind it at the far right. On the hill, centred at 64% of the width, a relaxed adult lies back in a wooden deck chair, seen from behind and the side, both hands clasped behind the head with elbows out, legs stretched and ankles crossed, looking up to the right at the sky. The face is turned away and has no detail. The person is large: head to ground is half the image height. On the grass to the LEFT of the chair, within arm's reach but clearly not being touched, sits a plain open laptop with a pale blank screen facing the viewer. A few grass tufts. The left half of the hill is empty apart from grass. Remove the floating windows, the cursor and the sun: above the hills there is nothing at all. The whole background behind the drawing is one perfectly flat, solid, pure magenta (#ff00ff) with no gradient, texture or shadow: it will be keyed out. No magenta or pink anywhere in the drawing itself. No text, letters, numbers or logos.

## Sunrise (dark)

- Files in `site/art/`: `rest-dark-{1440,2400}, rest-near-dark-{800,1200}`
- Ratio: 21:9
- Crop: 0, 0.36, 1, 1; phone 0.375, 0.36, 0.815, 1
- Input image: Sunrise (light)

> Relight this exact illustration for the dark hour before dawn. Keep the composition, framing, scale and every shape in exactly the same position. Near hill: very deep navy (#18233f) with barely lighter grass; far hill: #26355a. Chair, clothes and hair in deep navy and muted cobalt (#2a4a8f). A thin, cool pale-blue rim light (#a9c8ee) falls from the right along the arms, shoulder, legs, shoes, hair and chair rails. Skin is a dim slate blue (#7f97b8), not white. The laptop screen is a soft, dim blue (#7fa6dc), the only lit thing, with no glow around it. Outlines stay dark navy. Same flat printed ink style, no gradients. The whole background behind the drawing stays one perfectly flat, solid, pure magenta (#ff00ff) with no gradient, texture or glow: it will be keyed out. No magenta or pink in the drawing itself. No text, letters, numbers or logos.

## Hand (light)

- Files in `site/art/`: `hand-light-{360,720}`
- Ratio: 4:3
- Crop: 0, 0.17, 0.93, 1
- Input image: draft: open hand letting a cursor go

> Redraw only the hand from this draft as a finished illustration. Style: confident dark navy ink outlines (#151e37), pale ice-blue skin fill (#e8f1f8), flat cobalt (#2256bb) shadow shapes, a little fine hatching, no gradients. One adult right hand and forearm enters from the lower left corner and reaches up to the right, palm up, fingers relaxed and just opened, in the gesture of having let something small go into the air, the way one releases a bird. Anatomically correct: four fingers and one thumb. The forearm wears a rolled cobalt blue sleeve cuff that runs off the lower left corner of the image. The hand fills most of the frame and nothing else is drawn: remove the windows, the cursor and the dashed line. The whole background behind the drawing is one perfectly flat, solid, pure magenta (#ff00ff) with no gradient, texture or shadow: it will be keyed out. No magenta or pink anywhere in the drawing itself. No text, letters, numbers or logos.

## Hand (dark)

- Files in `site/art/`: `hand-dark-{360,720}`
- Ratio: 4:3
- Crop: 0, 0.17, 0.93, 1
- Input image: Hand (light)

> Relight this exact illustration for the dark hour before dawn. Keep the composition, framing, scale and every line in exactly the same position. Skin: dim slate blue (#8ba3c4); shadow shapes: deep cobalt (#25427f); sleeve: deep cobalt (#223f80) with navy shadows; outlines: dark navy (#0c1220); add a thin pale-blue rim light (#c3dbf7) along the upper edges of the thumb, fingers and wrist. Same flat printed ink style, no gradients. The whole background behind the drawing stays one perfectly flat, solid, pure magenta (#ff00ff) with no gradient, texture or glow: it will be keyed out. No magenta or pink in the drawing itself. No text, letters, numbers or logos.

## Evening (light)

- Files in `site/art/`: `evening-light-{1440,2400}, evening-near-light-{800,1200}`
- Ratio: 21:9
- Crop: 0, 0.31, 1, 0.95; phone 0.16, 0.31, 0.60, 0.95
- Input image: Sunrise (light)

> A new illustration in exactly the same style as this one, showing the same place and the same person at dusk, after the work is done. A very wide view: long, low, gently rolling hills fill only the bottom quarter of the image. The near hill is one flat deep navy (#15224f) that fills the bottom edge completely, with a few small grass tufts along its ridge; one more distant hill behind it is slate blue (#3a4d80). At 30% of the width, small, the same adult in the cobalt T-shirt and dark trousers strolls away along the ridge toward the left, seen from behind and the side, relaxed, the folded wooden deck chair tucked under one arm and the other arm swinging free. Person height is one third of the image height, in dusky muted blues with navy outlines. No laptop. Nothing else on the hills. The whole background behind the drawing stays one perfectly flat, solid, pure magenta (#ff00ff) with no gradient, texture or glow: it will be keyed out. No magenta or pink in the drawing itself. No text, letters, numbers or logos.

## Evening (dark)

- Files in `site/art/`: `evening-dark-{1440,2400}, evening-near-dark-{800,1200}`
- Ratio: 21:9
- Crop: 0, 0.31, 1, 0.95; phone 0.16, 0.31, 0.60, 0.95
- Input image: Evening (light)

> Relight this exact illustration for the last minutes of dusk, almost night. Keep the composition, framing, scale and every shape in exactly the same position. Near hill: very deep navy (#111a30) with barely lighter grass; far hill: #26355a. T-shirt: muted cobalt (#2a4a8f); trousers: navy (#1c2848); skin: dim slate blue (#7f97b8); hair: navy (#2a3860), clearly lighter than black; chair: slate blue. A thin, crisp pale-blue rim light (#b9d3f3) runs along the whole right side and top of the hair, face, shoulder, arm, legs, shoes and chair, so the figure reads clearly against a near-black sky. Same flat printed ink style, no gradients. The whole background behind the drawing stays one perfectly flat, solid, pure magenta (#ff00ff) with no gradient, texture or glow: it will be keyed out. No magenta or pink in the drawing itself. No text, letters, numbers or logos.
