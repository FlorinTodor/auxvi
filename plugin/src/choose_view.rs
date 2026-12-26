//! The choice of where the music comes from: four cards, Spotify's two over YouTube's two. Shown once, the first
//! time the panel (or the app on the phone) is opened, and again from the settings. A part of `screen`.

use super::*;
use crate::prefs::SOURCES;

/// What each of `prefs::SOURCES` is, in a line or two.
pub const ABOUT: [[&str; 2]; 4] = [
    ["Your library, playlists and search in the game.", "Needs Premium. No Spotify app has to be open."],
    ["Ready-made playlists, and your own by their link.", "No Premium: you sign in once. Ads may play."],
    ["Your own playlists and liked songs, no ads.", "You sign in to YouTube once."],
    ["Search and play anything, right away.", "No account. YouTube's ads may play."],
];
pub const DOES: [&str; 4] = ["Connect", "Use free", "Connect", "Use free"];

pub fn place(at: usize) -> [i32; 4] {
    [120 + (at % 2) as i32 * 670, 170 + (at / 2) as i32 * 240, 650, 220]
}

pub(super) fn panel(screen: &mut Screen, at: usize, hints: &Hints, look: Look, first: bool) -> Vec<Sprite> {
    let painted_for = format!("choose {first} {hints:?} {:?}", screen.stay);
    if painted_for != screen.painted_for {
        screen.painted_for = painted_for;
        let Layer { canvas, version, .. } = &mut screen.layers[PAGE];
        let fonts = &screen.fonts;
        canvas.clear();
        let middle = PANEL[0] as f32 / 2.0;
        canvas.text_mid(fonts, Face::Bold, 38.0, middle, 82.0, WHITE, "Where does your music come from?");
        canvas.text_mid(fonts, Face::Regular, 20.0, middle, 122.0, GREY, "You can change it any time in Settings, under Music from.");
        for (card, name) in SOURCES.iter().enumerate() {
            let [x, y, w, h] = place(card);
            canvas.round([x, y, w, h], 14.0, TILE_GROUND);
            if card >= 2 { crate::ytmusic::draw_sign(canvas, (x + 28) as f32, (y + 30) as f32, 72.0) } else { logo(canvas, (x + 28) as f32, (y + 30) as f32, 72.0) }
            let left = (x + 124) as f32;
            canvas.text(fonts, Face::Bold, 28.0, left, (y + 60) as f32, WHITE, name);
            for (line, words) in ABOUT[card].iter().enumerate() {
                canvas.text_in(fonts, Face::Regular, 19.0, left, (y + 98 + line as i32 * 28) as f32, (w - 144) as f32, GREY, words);
            }
            let wide = fonts.width(Face::Bold, 18.0, DOES[card]).round() as i32 + 44;
            let paid = card % 2 == 0;
            canvas.round([x + 124, y + 154, wide, 42], 21.0, if paid { WHITE } else { CHIP });
            canvas.text_mid(fonts, Face::Bold, 18.0, (x + 124) as f32 + wide as f32 / 2.0, (y + 181) as f32, if paid { BLACK } else { WHITE }, DOES[card]);
        }
        stay_view::paint(canvas, fonts, &screen.stay, hints, "Choose", if first { "Close" } else { "Back" }, false, false);
        *version += 1;
    }
    let on_screen = |[x, y, w, h]: [f32; 4]| [PANEL_AT[0] + x, PANEL_AT[1] + y, w, h];
    let all = [0.0, 0.0, PANEL[0] as f32, PANEL[1] as f32];
    let mut sprites = nine(ROUND_AT, on_screen(all), [GROUND[0], GROUND[1], GROUND[2], look.ground.max(205)]);
    let peeks = matches!(screen.stay, crate::stay::Foot::Peek { .. });
    let area = place(at.min(3)).map(|value| value as f32);
    if !peeks {
        sprites.extend(nine(ROUND_AT, on_screen(area), FOCUS));
    }
    sprites.push(whole(PAGE, on_screen(all)));
    if !peeks {
        sprites.extend(nine(RING_AT, on_screen(grown(area, 4)), WHITE));
    }
    sprites
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_four_cards_lie_over_the_foot_and_their_words_fit() {
        let fonts = Fonts::load().expect("a font");
        for card in 0..4 {
            let [x, y, w, h] = place(card);
            assert!(x + w <= PANEL[0] as i32 - 100 && y + h < HINTS_TOP);
            assert!(ABOUT[card].iter().all(|line| fonts.width(Face::Regular, 19.0, line) <= (w - 144) as f32));
        }
    }
}
