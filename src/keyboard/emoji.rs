//! The emoji in the order of Unicode, and which ones belong to a word.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emoji {
    pub text: String,
    /// The same with the five tones of skin, if it has them.
    pub tones: Vec<String>,
}

pub struct Group {
    /// An emoji that stands for the group.
    pub sign: &'static str,
    pub emoji: Vec<Emoji>,
}

/// The groups in Unicode's order, with their signs.
const SIGNS: [(&str, &str); 9] = [
    ("Smileys & Emotion", "😀"),
    ("People & Body", "👋"),
    ("Animals & Nature", "🐻"),
    ("Food & Drink", "🍔"),
    ("Travel & Places", "🚗"),
    ("Activities", "⚽"),
    ("Objects", "💡"),
    ("Symbols", "🔣"),
    ("Flags", "🏁"),
];

/// Words that mean another emoji than the one that is named like them, or none that is.
const MEANT: &str = "love ❤️ heart ❤️ loved 🥰 happy 😊 smile 😊 sad 😢 cry 😭 crying 😭 angry 😠 mad 😡 lol 😂 haha 😂 \
    hahaha 🤣 funny 😂 thanks 🙏 thank 🙏 please 🙏 pray 🙏 ok 👌 okay 👌 yes 👍 good 👍 great 👍 no 👎 bad 👎 hi 👋 \
    hello 👋 bye 👋 kiss 😘 kisses 😘 hug 🤗 hugs 🤗 cool 😎 wow 😮 omg 😱 scared 😨 sleep 😴 tired 😴 sick 🤒 think 🤔 \
    hmm 🤔 birthday 🎂 cake 🎂 party 🎉 congratulations 🎉 congrats 🎉 christmas 🎄 halloween 🎃 beer 🍺 beers 🍻 \
    coffee ☕ tea 🍵 wine 🍷 cheers 🥂 food 🍽️ dinner 🍽️ lunch 🍽️ breakfast 🍳 burger 🍔 fries 🍟 chicken 🍗 \
    sushi 🍣 bread 🍞 egg 🥚 eggs 🥚 cheese 🧀 apple 🍎 banana 🍌 dog 🐶 dogs 🐶 cat 🐱 cats 🐱 fish 🐟 bird 🐦 sun ☀️ \
    sunny ☀️ rain 🌧️ raining 🌧️ snow ❄️ cold 🥶 hot 🥵 fire 🔥 lit 🔥 car 🚗 drive 🚗 driving 🚗 plane ✈️ flight ✈️ \
    fly ✈️ train 🚆 bus 🚌 bike 🚲 home 🏠 house 🏠 work 💼 school 🏫 money 💰 phone 📱 call 📞 music 🎵 song 🎵 \
    movie 🎬 movies 🎬 game 🎮 games 🎮 football 🏈 soccer ⚽ basketball 🏀 win 🏆 winner 🏆 strong 💪 gym 💪 run 🏃 \
    dance 💃 dancing 💃 baby 👶 king 👑 queen 👑 star ⭐ moon 🌙 night 🌙 flower 🌸 flowers 💐 tree 🌳 beach 🏖️ \
    gift 🎁 present 🎁 time ⏰ alarm ⏰ idea 💡 book 📖 books 📚 write ✍️ shopping 🛍️ camera 📷 photo 📷 luck 🍀 lucky 🍀 \
    shrug 🤷 idk 🤷 facepalm 🤦 clap 👏 bravo 👏 wink 😉 sorry 😔 poop 💩 shit 💩 ghost 👻 dead 💀 skull 💀 eyes 👀 \
    look 👀 hundred 💯 perfect 👌 deal 🤝 peace ✌️ rock 🤘 rocket 🚀 world 🌍 earth 🌍 boom 💥 warning ⚠️";

pub fn groups(list: &str) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for line in list.lines() {
        let mut fields = line.split('\t');
        let (Some(text), Some(name)) = (fields.next(), fields.next()) else { continue };
        if text == "#" {
            let sign = SIGNS.iter().find(|(known, _)| *known == name).map_or("❔", |(_, sign)| sign);
            groups.push(Group { sign, emoji: Vec::new() });
        } else if let Some(group) = groups.last_mut() {
            group.emoji.push(Emoji { text: text.to_string(), tones: fields.map(str::to_string).collect() });
        }
    }
    groups
}

/// The emoji of a word, for those that have one.
pub fn by_word(list: &str) -> HashMap<String, String> {
    let named = list
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some((fields.next()?, fields.next()?))
        })
        .filter(|(text, name)| *text != "#" && name.len() > 2 && name.bytes().all(|letter| letter.is_ascii_lowercase()))
        .map(|(text, name)| (name.to_string(), text.to_string()));
    let meant: Vec<&str> = MEANT.split_whitespace().collect();
    let meant = meant.chunks_exact(2).map(|pair| (pair[0].to_string(), pair[1].to_string()));
    named.chain(meant).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_has_its_sign_and_emoji() {
        let [_, _, list] = super::super::words::parts().unwrap();
        let groups = groups(&list);
        assert_eq!(groups.len(), SIGNS.len());
        for group in &groups {
            assert!(group.sign != "❔" && group.emoji.len() > 50);
        }
        let wave = groups[1].emoji.iter().find(|emoji| emoji.text == "👋").unwrap();
        assert_eq!(wave.tones, ["👋🏻", "👋🏼", "👋🏽", "👋🏾", "👋🏿"]);
    }

    #[test]
    fn words_have_their_emoji() {
        let [_, _, list] = super::super::words::parts().unwrap();
        let words = by_word(&list);
        assert_eq!((words["pizza"].as_str(), words["love"].as_str()), ("🍕", "❤️"));
        // Each of them is one of Unicode's.
        for pair in MEANT.split_whitespace().collect::<Vec<_>>().chunks(2) {
            assert!(list.contains(&format!("{}\t", pair[1])), "{pair:?}");
        }
    }
}
