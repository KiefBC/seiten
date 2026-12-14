//! Reviewed public TVDB episode IDs in provider order, split at every gap,
//! conflict and classification change. Range bounds come from the cited
//! editions of the guides. A newly aired episode requires its own evidence.
use super::Range;
use crate::EpisodeType::{AnimeCanon, Canon, Filler, Mixed};

pub(super) const RANGES: &[Range] = &[
    // Blood of Zeus. Original Netflix story, aired order, current TVDB series 473467.
    Range {year:2020,season:1,first:1,kind:AnimeCanon,source:"https://www.netflix.com/title/81001988",tvdb:&[11595214,11595215,11595216,11595217,11595218,11595219,11595220,11595221]},
    Range {year:2020,season:2,first:1,kind:AnimeCanon,source:"https://www.netflix.com/title/81001988",tvdb:&[11595234,11595235,11595236,11595237,11595238,11595239,11595240,11595241]},
    Range {year:2020,season:3,first:1,kind:AnimeCanon,source:"https://www.netflix.com/title/81001988",tvdb:&[11595248,11595249,11595250,11595251,11595252,11595253,11595254,11595255]},
    // Baki the Grappler
    Range { year: 2001, season: 1, first: 1, kind: Canon, source: "https://iwatchitall.com/filler-list/baki/", tvdb: &[454191, 454201, 454211, 454221, 454231, 454241, 454251, 454261, 454271, 454281, 454291, 454301, 454311, 454321, 454331, 454341, 454351, 454361, 454371, 454381, 454391, 454401, 454411, 454421] },
    Range { year: 2001, season: 2, first: 1, kind: Canon, source: "https://iwatchitall.com/filler-list/baki/", tvdb: &[454431, 454441, 454451, 454461, 454471, 454481, 454491, 454501, 454511, 454521, 454531, 454541, 454551, 454561, 454571, 454581, 454591, 454601, 454611, 454621, 454631, 454641, 454651, 647821] },
    // Baki (2018)
    Range { year: 2018, season: 1, first: 1, kind: Canon, source: "https://iwatchitall.com/filler-list/baki/", tvdb: &[6720105, 6721650, 6721652, 6721654, 6721656, 6721658, 6721659, 6721660, 6721661, 6721662, 6721664, 6721665, 6721666, 6721667, 6721670, 6721671, 6721672, 6721673, 6721675, 6721676, 6721680, 6721682, 6721683, 6721684, 6721685, 6721686] },
    Range { year: 2018, season: 2, first: 1, kind: Canon, source: "https://iwatchitall.com/filler-list/baki/", tvdb: &[7673993, 7767329, 7767330, 7767331, 7767333, 7767334, 7767336, 7767338, 7767340, 7767342, 7767344, 7767346, 7767348] },
    // Baki Hanma
    Range { year: 2021, season: 1, first: 1, kind: Canon, source: "https://bingerun.com/filler/baki/", tvdb: &[8530933, 8640523, 8640524, 8640525, 8640526, 8640527, 8640528, 8640529, 8640530, 8640531, 8796357, 8796358] },
    Range { year: 2021, season: 2, first: 1, kind: Canon, source: "https://bingerun.com/filler/baki/", tvdb: &[9794289, 9919455, 9919456, 9919457, 9919458, 9919459, 9919460, 9919461, 9919462, 9919463, 9919464, 9919465, 9919466, 9794292, 9970620, 9970621, 9970622, 9970623, 9970624, 9970625, 9970626, 9970627, 9970628, 9970629, 9970630, 9970631, 9970632] },
    // BAKI-DOU: The Invincible Samurai
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://animesensei.app/anime/baki-dou-the-invincible-samurai", tvdb: &[11322971, 11580621, 11580622, 11580623, 11580624, 11580625, 11580626, 11580627, 11580628, 11580629, 11580630, 11580631, 11580632, 11825661, 11825662, 11825663, 11825664, 11825665, 11825666, 11825667, 11825668, 11825669, 11825670, 11825671, 11825672] },
    // S1 10 and 16 disputed: https://iridiumeye.wordpress.com/2025/12/06/basilisk-2005-anime-series-review/
    // Basilisk
    Range { year: 2005, season: 1, first: 1, kind: Canon, source: "https://www.animeguias.com/anime/basilisk-kouga-ninpou-chou", tvdb: &[298113, 298114, 298115, 298116, 298117, 298171, 298172, 298173, 298174] },
    Range { year: 2005, season: 1, first: 11, kind: Canon, source: "https://www.animeguias.com/anime/basilisk-kouga-ninpou-chou", tvdb: &[298176, 298177, 303380, 303381, 303382] },
    Range { year: 2005, season: 1, first: 17, kind: Canon, source: "https://www.animeguias.com/anime/basilisk-kouga-ninpou-chou", tvdb: &[303384, 303385, 303386, 303387, 305187, 305188, 305189, 305190] },
    // Ouka episode guide: https://www.rottentomatoes.com/tv/basilisk_the_ouka_ninja_scrolls/s01
    // Basilisk
    Range { year: 2005, season: 2, first: 1, kind: Canon, source: "https://fillercharts.com/anime/basilisk-ouka-ninpouchou/", tvdb: &[6402598, 6495157, 6506952, 6520556, 6522420, 6540326, 6550872, 6563390, 6576989, 6588204, 6601351, 6611556, 6619802, 6632768, 6642882, 6661816, 6661817, 6681268, 6685032, 6684744, 6684745, 6684746, 6684747, 6684748] },
    // Chained Soldier
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/mato-seihei-no-slave/", tvdb: &[8846647, 10190277, 10190278, 10190279, 10190282, 10190284, 10190286, 10190288, 10190291, 10190294, 10190297, 10190300] },
    Range { year: 2024, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/mato-seihei-no-slave/", tvdb: &[10398389, 11524567, 11524568, 11524569, 11524570, 11524571, 11524572, 11524573, 11524574, 11524575, 11524576, 11524577] },
    // Frieren: Beyond Journey's End
    Range { year: 2023, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/frieren-beyond-journeys-end/", tvdb: &[9350138, 9993737, 9993738, 9993739, 9993740, 9993741, 9993742, 9993743, 9993744, 9993745, 9993746, 9993747, 10057050, 10057051, 10057052, 10057054, 10057056, 10057058, 10057061, 10057064, 10057067, 10057069, 10057071, 10057072, 10057073, 10086091, 10086092, 10086093] },
    Range { year: 2023, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/frieren-beyond-journeys-end/", tvdb: &[10719109, 11447765, 11447766, 11447767, 11447768, 11447769, 11447770, 11447771, 11447772, 11447773] },
    // Kakegurui
    Range { year: 2017, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/kakegurui/", tvdb: &[6060431, 6148634, 6148635, 6148636, 6165509, 6165511, 6165513, 6165517, 6165520, 6165523, 6165525] },
    Range { year: 2017, season: 1, first: 12, kind: Filler, source: "https://www.animefillerguide.com/anime/kakegurui/", tvdb: &[6165527] },
    Range { year: 2017, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/kakegurui/", tvdb: &[6927472, 6944329, 6944330, 6944332, 6944333, 6944334, 6944335, 6944336, 6944337, 6944338] },
    Range { year: 2017, season: 2, first: 11, kind: Filler, source: "https://www.animefillerguide.com/anime/kakegurui/", tvdb: &[6944339, 6944340] },
    // Kengan Ashura
    Range { year: 2019, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/kengan-ashura/", tvdb: &[7148359, 7285405, 7285407, 7285411, 7285478, 7285479, 7285480, 7285482, 7285483, 7285484, 7285486, 7285487, 7340559, 7417535, 7417536, 7417538, 7417540, 7417541, 7417542, 7417543, 7417544, 7417545, 7417546, 7417547] },
    Range { year: 2019, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/kengan-ashura/", tvdb: &[10038750, 10041080, 10041081, 10041083, 10041085, 10041087, 10041088, 10041089, 10041090, 10041091, 10041092, 10041093] },
    // Re: Monster
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/remonster/", tvdb: &[10031590, 10405622, 10405623, 10405624, 10405625, 10405626, 10405627, 10405628, 10405629, 10405630, 10405631, 10405632] },
    // Rooster Fighter
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/rooster-fighter/", tvdb: &[10606334, 11597572, 11597573, 11597574, 11597575, 11597576, 11597577, 11597578, 11597579, 11597580, 11597581, 11597582] },
    // Sakamoto Days
    Range { year: 2025, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/sakamoto-days/", tvdb: &[10501942, 10799918, 10799919, 10799920, 10799921, 10799922, 10799923, 10799924, 10799925, 10799926, 10799927, 10799928, 10799929, 10842949, 10842950, 10842951, 10842952, 10842953, 10842954, 10842955, 10842956, 10842957] },
    // Shangri-La Frontier
    Range { year: 2023, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/shangri-la-frontier/", tvdb: &[9659268, 9967390, 9967391, 9967392, 9967393, 9967395, 9967397, 9967399, 9967401, 9967403, 9967405, 9967408, 10119396, 10119397, 10119398, 10119399, 10119400, 10119401, 10119402, 10119403, 10119404, 10119405, 10119406, 10119407, 10119408] },
    Range { year: 2023, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/shangri-la-frontier/", tvdb: &[10415996, 10580453, 10580454, 10580455, 10580456, 10580458, 10580460, 10580462, 10580464, 10580465, 10580466, 10580467, 10580468, 10580469, 10580470, 10580471, 10580472, 10580473, 10580474, 10580475, 10580476, 10580477, 10580478, 10580479, 10719112] },
    // Solo Leveling
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/solo-leveling/", tvdb: &[7979142, 10190441, 10190442, 10190443, 10190444, 10190445, 10190446, 10190447, 10190448, 10190449, 10190450, 10190451] },
    Range { year: 2024, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/solo-leveling/", tvdb: &[10414110, 10730597, 10843935, 10843936, 10843937, 10843938, 10843939, 10843940, 10843941, 10843942, 10843943, 10843944, 10843945] },
    // The Apothecary Diaries
    Range { year: 2023, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/the-apothecary-diaries/", tvdb: &[9620307, 9973394, 9973395, 9973396, 9973397, 9973398, 9973399, 9973400, 9973401, 9973402, 9973403, 9973404, 9973405, 10102917, 10102918, 10102919, 10102920, 10102921, 10102922, 10102923, 10102924, 10102925, 10102926, 10102927] },
    Range { year: 2023, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/the-apothecary-diaries/", tvdb: &[10400908, 10756303, 10756304, 10756305, 10756306, 10756307, 10756308, 10756309, 10756310, 10756311, 10756312, 10756313, 10756314, 10756315, 10756316, 10756317, 10756318, 10756319, 10756320, 10756321, 10756322, 10842650, 10842651, 10842652] },
    // Tougen Anki
    Range { year: 2025, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/tougen-anki/", tvdb: &[10485179, 11217515, 11217516, 11217517, 11217518, 11217519, 11217520, 11217521, 11217522, 11217523, 11217524] },
    Range { year: 2025, season: 1, first: 12, kind: Filler, source: "https://www.animefillerguide.com/anime/tougen-anki/", tvdb: &[11217525] },
    Range { year: 2025, season: 1, first: 13, kind: Canon, source: "https://www.animefillerguide.com/anime/tougen-anki/", tvdb: &[11217526, 11217527, 11217528, 11217529, 11217530, 11217531, 11217532, 11217533, 11217534, 11217535, 11217536, 11217537] },
    Range { year: 2025, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/tougen-anki/", tvdb: &[11524061, 12015213, 12015214, 12015215, 12015216, 12015217, 12015218, 12015219, 12015220, 12015221] },
    // WIND BREAKER
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/wind-breaker/", tvdb: &[9701128, 10378862, 10378863, 10378864, 10378865, 10378866, 10378867, 10378868, 10378869, 10378870, 10378871, 10378872, 10466551] },
    Range { year: 2024, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/wind-breaker/", tvdb: &[10565210, 11019671, 11019672, 11019673, 11019674, 11019675, 11019676, 11019677, 11019678, 11019679, 11019680, 11019681] },
    // Witch Hat Atelier
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/witch-hat-atelier/", tvdb: &[9095554, 11697830, 11697831, 11697832, 11697833, 11697834, 11697835, 11697836, 11697837, 11697838, 11697839, 11697840, 11707369] },
    // World Trigger
    Range { year: 2014, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/world-trigger/", tvdb: &[4937464, 5004921, 5004922, 5004923, 5027811, 5027812, 5027813, 5027814, 5054063, 5054064, 5071905, 5071906, 5083264, 5091958, 5105392, 5105397, 5105398, 5105399, 5107719, 5112391, 5112392, 5151482, 5151483, 5172822, 5182425, 5183402, 5183403, 5183404, 5183405, 5183406, 5227651, 5227652, 5232999, 5233000, 5233001, 5259100, 5262755, 5262756, 5262757, 5262758, 5262759, 5262760, 5262761, 5262762, 5262763, 5262764, 5262765] },
    Range { year: 2014, season: 1, first: 48, kind: Filler, source: "https://www.animefillerguide.com/anime/world-trigger/", tvdb: &[5262766] },
    Range { year: 2014, season: 1, first: 64, kind: Canon, source: "https://www.animefillerguide.com/anime/world-trigger/", tvdb: &[5490761, 5498742, 5501668, 5515437, 5515438, 5515439, 5540601, 5551478, 5555828, 5563202] },
    Range { year: 2014, season: 2, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/world-trigger/", tvdb: &[8013957, 8118151, 8118154, 8118156, 8168791, 8168792, 8168793, 8168794, 8168795, 8168796, 8168797, 8168798] },
    Range { year: 2014, season: 3, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/world-trigger/", tvdb: &[8600517, 8766363, 8787344, 8798892, 8825367, 8826415, 8826434, 8826435, 8826436, 8826437, 8826438, 8826439, 8913504, 8913505] },
    // Mushoku Tensei: Jobless Reincarnation
    Range { year: 2021, season: 1, first: 1, kind: Canon, source: "https://nofiller-anime.com/series/mushoku-tensei.html", tvdb: &[7599811, 8109812, 8109809, 8117854, 8145557, 8145558, 8145559, 8145560, 8145561, 8145562, 8145563, 8414424, 8722586, 8722587, 8722588, 8722589, 8722590, 8722591, 8722592, 8722593, 8722594, 8722595, 8722596] },
    Range { year: 2021, season: 2, first: 1, kind: Canon, source: "https://nofiller-anime.com/series/mushoku-tensei.html", tvdb: &[9862482, 9862483, 9862484, 9862485, 9862486, 9862487, 9862488, 9862490, 9862491, 9862492, 9862493, 9872689, 9885753, 9885754, 9885755, 9885756, 9885757, 9885758, 9885759, 9885760, 9885761, 9885762, 9885763, 9885764] },
    // The Eminence in Shadow
    Range { year: 2022, season: 1, first: 1, kind: Canon, source: "https://nofiller-anime.com/series/the-eminence-in-shadow.html", tvdb: &[8806492, 9360997, 9360998, 9360999, 9361001, 9361003, 9361004, 9361005, 9361006, 9361007, 9361008, 9361009, 9361010, 9369167, 9369168, 9369169, 9369170, 9369171, 9369172, 9369173] },
    Range { year: 2022, season: 2, first: 1, kind: Canon, source: "https://nofiller-anime.com/series/the-eminence-in-shadow.html", tvdb: &[9631534, 10001141, 10001142, 10001143, 10001144, 10001145, 10001146] },
    Range { year: 2022, season: 2, first: 8, kind: Filler, source: "https://nofiller-anime.com/series/the-eminence-in-shadow.html", tvdb: &[10001147] },
    Range { year: 2022, season: 2, first: 9, kind: Canon, source: "https://nofiller-anime.com/series/the-eminence-in-shadow.html", tvdb: &[10001148, 10001149, 10001150, 10001151] },
    // Jormungand
    Range { year: 2012, season: 1, first: 1, kind: Canon, source: "https://animesensei.app/anime/jormungand", tvdb: &[4304179, 4304180, 4305414, 4305415, 4305416, 4305417, 4305418, 4305419, 4305420, 4305421, 4305422, 4305423, 4305413, 4411117, 4411118, 4411119, 4411120, 4411121, 4411122, 4411123, 4411124, 4411125, 4411126, 4411127] },
    // Both manga adaptations. Leave S2E14 (series recap) unclassified.
    // Kaiji
    Range { year: 2007, season: 1, first: 1, kind: Canon, source: "https://en.wikipedia.org/wiki/List_of_Kaiji_episodes", tvdb: &[357040, 357041, 357042, 357043, 357044, 357045, 357046, 357047, 357048, 357049, 357050, 357051, 357052, 357053, 357055, 357058, 357059, 357060, 357061, 357062, 361043, 361044, 361049, 361045, 361048, 361050] },
    Range { year: 2007, season: 2, first: 1, kind: Canon, source: "https://en.wikipedia.org/wiki/List_of_Kaiji_episodes", tvdb: &[4062341, 4062351, 4062361, 4062371, 4062381, 4062391, 4062401, 4062411, 4062421, 4062431, 4062441, 4062451, 4062461] },
    Range { year: 2007, season: 2, first: 15, kind: Canon, source: "https://en.wikipedia.org/wiki/List_of_Kaiji_episodes", tvdb: &[4130606, 4145135, 4145136, 4149345, 4160183, 4160184, 4162257, 4162258, 4162259, 4179070, 4179071, 4469686] },
    // Tower of God
    Range { year: 2020, season: 1, first: 1, kind: Canon, source: "https://pickup.moe/anime/tower-of-god", tvdb: &[7580214, 7659830, 7663521, 7663523, 7663524, 7663527, 7663529, 7663532, 7663533, 7663534, 7663536, 7663537, 7663539] },
    Range { year: 2020, season: 2, first: 1, kind: Canon, source: "https://pickup.moe/anime/tower-of-god", tvdb: &[10075790, 10563857, 10563858, 10563859, 10563860, 10563861, 10563862, 10563863, 10563864, 10563865, 10563866, 10563867, 10563868, 10684068, 10684069, 10684070, 10684071, 10684072, 10684073, 10684074, 10684075, 10684076, 10684077, 10730762, 10730763, 10730764] },
    // Original anime story episodes, independent of manga continuity.
    // BNA
    Range { year: 2020, season: 1, first: 1, kind: AnimeCanon, source: "https://bna-anime.com/story/12.php", tvdb: &[7489493, 7642599, 7642600, 7642605, 7642607, 7642608, 7644862, 7728049, 7728050, 7728051, 7728052, 7728053] },
    // Cyberpunk: Edgerunners
    Range { year: 2022, season: 1, first: 1, kind: AnimeCanon, source: "https://media.netflix.com/en/only-on-netflix/81054853", tvdb: &[8761901, 8865679, 8865680, 8865681, 8865682, 8865683, 8865684, 8865685, 8865686, 8865687] },
    // Cyberpunk: Edgerunners
    Range { year: 2022, season: 2, first: 1, kind: AnimeCanon, source: "https://www.cyberpunk.net/en/edgerunners2", tvdb: &[11229710, 11229818, 11229819, 11229820, 11229821, 11229822, 11229823, 11229824, 11229825, 11229826] },
    // Dragon Ball DAIMA
    Range { year: 2024, season: 1, first: 1, kind: AnimeCanon, source: "https://dragon-ball-official.com/news/01_3533.html", tvdb: &[10086625, 10740817, 10750291, 10750335, 10750336, 10750337, 10750338, 10750339, 10750340, 10750341, 10851841, 10860355, 10872178, 10900689, 10912220, 10912467, 10912468, 10912469, 10912470, 10912471] },
    // Gundam: Requiem for Vengeance
    Range { year: 2024, season: 1, first: 1, kind: AnimeCanon, source: "https://about.netflix.com/en/news/trailer-gundam-requiem-for-vengeance-coming-to-netflix-october-17", tvdb: &[10400818, 10400819, 10400820, 10400821, 10400822, 10400823] },
    // Lazarus
    Range { year: 2025, season: 1, first: 1, kind: AnimeCanon, source: "https://www.adultswim.com/videos/lazarus", tvdb: &[9907441, 10368105, 10368106, 10368107, 10368108, 10368109, 10368110, 10368111, 10368113, 10368114, 10368115, 10368116, 10368117] },
    // Metallic Rouge
    Range { year: 2024, season: 1, first: 1, kind: AnimeCanon, source: "https://metallicrouge.jp/episodes/episodes13.html", tvdb: &[9685378, 10233959, 10233960, 10233961, 10233962, 10233963, 10233965, 10233967, 10233969, 10233971, 10233973, 10233975, 10369797] },
    // Ninja Kamui
    Range { year: 2024, season: 1, first: 1, kind: AnimeCanon, source: "https://www.adultswim.com/videos/ninja-kamui", tvdb: &[9184574, 10305361, 10306081, 10306082, 10306083, 10307474, 10307475, 10307476, 10307477, 10307478, 10307479, 10307480, 10457861] },
    // TO BE HERO X
    Range { year: 2025, season: 1, first: 1, kind: AnimeCanon, source: "https://www.crunchyroll.com/watch/G7PU3D9Z5", tvdb: &[10931611, 11055670, 11055671, 11055672, 11055674, 11055676, 11055678, 11055680, 11055682, 11055683, 11055684, 11055685, 11065312, 11069543, 11069544, 11069545, 11069546, 11069547, 11069548, 11069549, 11069550, 11069551, 11069552, 11069553] },
    // Mononoke
    Range { year: 2007, season: 1, first: 1, kind: AnimeCanon, source: "https://en.wikipedia.org/wiki/Mononoke_%28TV_series%29", tvdb: &[412569, 412570, 412571, 412572, 412573, 412574, 412575, 412576, 412577, 412578, 412579, 412580] },
    // The Vision of Escaflowne
    Range { year: 1996, season: 1, first: 1, kind: AnimeCanon, source: "https://en.wikipedia.org/wiki/The_Vision_of_Escaflowne", tvdb: &[235394, 235395, 235396, 235397, 235398, 235399, 235400, 235401, 235402, 235403, 235404, 235405, 235406, 235407, 235408, 235409, 235410, 235411, 235412, 235413, 235414, 235415, 235416, 235417, 235418, 235419] },
    // Xam'd: Lost Memories
    Range { year: 2008, season: 1, first: 1, kind: AnimeCanon, source: "https://en.wikipedia.org/wiki/Xam%27d%3A_Lost_Memories", tvdb: &[383611, 383612, 383613, 383614, 383615, 383616, 383617, 383618, 385523, 387735, 388889, 390812, 393015, 407333, 407335, 411564, 411565, 416361, 416362, 418357, 419969, 422969, 427230, 427546, 430112, 434041] },
    // Additional reviewed editions. Split at gaps, disputes and unverified positions.
    // A Wild Last Boss Appeared!
    // https://wheredoestheanimeleaveoff.com/where-does-the-a-wild-last-boss-appeared-anime-end-in-the-light-novel/
    Range { year: 2025, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/yasei-no-last-boss-ga-arawareta/", tvdb: &[10955467, 11363226, 11363227, 11363228, 11363229, 11363230, 11363231, 11363232, 11363233, 11363234, 11363235, 11363236] },
    // https://www.screend.co/media/a-wild-last-boss-appeared-dab8f7cc/season/2
    Range { year: 2025, season: 2, first: 1, kind: Canon, source: "https://fillercharts.com/anime/yasei-no-last-boss-2/", tvdb: &[11516505, 12003745, 12003746, 12003747, 12003748, 12003749, 12003750, 12003751] },
    // Afro Samurai
    // https://fillercharts.com/anime/afro-samurai/
    Range { year: 2007, season: 1, first: 1, kind: AnimeCanon, source: "https://en.wikipedia.org/wiki/Afro_Samurai", tvdb: &[318340, 318341, 318342, 319020, 319366] },
    // Akagi
    // https://en.wikipedia.org/wiki/List_of_Akagi_episodes
    Range { year: 2005, season: 1, first: 1, kind: Canon, source: "https://riichikit.com/blog/akagi-anime-26-episode-guide-and-kaiji-comparison", tvdb: &[365057, 365058, 365059, 365060, 365061, 365062, 365063, 365064, 365065, 365066, 365067, 365068, 365069, 365070, 365071, 365072, 365073, 365074, 365075, 365076, 365077, 365078, 365079, 365080, 365081, 365082] },
    // Angel Cop
    // https://sf-encyclopedia.com/entry/angel_cop
    Range { year: 1989, season: 1, first: 1, kind: AnimeCanon, source: "https://en.wikipedia.org/wiki/Angel_Cop", tvdb: &[347194, 347195, 347196, 347197, 347198, 347199] },
    // Avatar: The Last Airbender
    // https://comicbook.com/anime/news/avatar-the-last-airbender-atla-filler-episodes-creators/
    Range { year: 2005, season: 1, first: 1, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[155935, 155936, 155937] },
    Range { year: 2005, season: 1, first: 4, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[155938, 155939, 155940] },
    Range { year: 2005, season: 1, first: 7, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[155941, 155942] },
    Range { year: 2005, season: 1, first: 9, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[155943, 155944] },
    Range { year: 2005, season: 1, first: 11, kind: Filler, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[155945] },
    Range { year: 2005, season: 1, first: 12, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[155946, 295482] },
    Range { year: 2005, season: 1, first: 14, kind: Filler, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[155947] },
    Range { year: 2005, season: 1, first: 15, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[300635] },
    Range { year: 2005, season: 1, first: 16, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[301700] },
    Range { year: 2005, season: 1, first: 17, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[295483] },
    Range { year: 2005, season: 1, first: 18, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[301701, 301702, 301703] },
    // https://arcline.watch/paths/avatar-complete?depth=optional
    Range { year: 2005, season: 2, first: 1, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[306981] },
    Range { year: 2005, season: 2, first: 2, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[306982] },
    Range { year: 2005, season: 2, first: 3, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[306983] },
    Range { year: 2005, season: 2, first: 4, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[306984] },
    Range { year: 2005, season: 2, first: 5, kind: Filler, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[307195] },
    Range { year: 2005, season: 2, first: 6, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[307196, 307197] },
    Range { year: 2005, season: 2, first: 8, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[307198] },
    Range { year: 2005, season: 2, first: 9, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[307199, 310035] },
    Range { year: 2005, season: 2, first: 11, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[310036, 310037, 310038] },
    Range { year: 2005, season: 2, first: 14, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[310039] },
    Range { year: 2005, season: 2, first: 15, kind: Filler, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[310040] },
    Range { year: 2005, season: 2, first: 17, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[310042, 314752, 314753, 314754] },
    // https://en.wikipedia.org/wiki/Sozin%27s_Comet
    Range { year: 2005, season: 3, first: 1, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312688] },
    Range { year: 2005, season: 3, first: 2, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312689] },
    Range { year: 2005, season: 3, first: 3, kind: Filler, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312690] },
    Range { year: 2005, season: 3, first: 4, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312691, 312692] },
    Range { year: 2005, season: 3, first: 6, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312693] },
    Range { year: 2005, season: 3, first: 7, kind: Filler, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312694] },
    Range { year: 2005, season: 3, first: 8, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312695] },
    Range { year: 2005, season: 3, first: 9, kind: Filler, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312696] },
    Range { year: 2005, season: 3, first: 10, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312697, 312698, 312699, 312700, 312701, 312702] },
    Range { year: 2005, season: 3, first: 16, kind: Mixed, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312703] },
    Range { year: 2005, season: 3, first: 17, kind: Filler, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312704] },
    Range { year: 2005, season: 3, first: 18, kind: AnimeCanon, source: "https://www.epicdope.com/complete-avatar-the-last-airbender-filler-guide-to-enjoy-the-story/", tvdb: &[312705, 312706, 312707, 376043] },
    // Black Torch
    // https://www.animatetimes.com/news/details.php?id=1789630161
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/black-torch/", tvdb: &[11013769, 11872123, 11872124, 11872125, 11872126, 11872127, 11872128, 11872129, 11872130, 11872131, 11872132, 11872133] },
    // Blue Eye Samurai
    Range { year: 2023, season: 1, first: 1, kind: AnimeCanon, source: "https://www.netflix.com/title/81144203", tvdb: &[9752128, 10086869, 10086870, 10086871, 10086872, 10086873, 10086874, 10125426] },
    // Daemons of the Shadow Realm
    // https://fillercharts.com/anime/yomi-no-tsugai/
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://animesensei.app/anime/daemons-of-the-shadow-realm", tvdb: &[11231088, 11591469, 11591470, 11591471, 11591472, 11591473, 11591474, 11591475, 11591476, 11591477, 11591478, 11591479, 11591480, 11591481, 11591482, 11591483, 11591484, 11591485, 11591486, 11591487, 11671321, 11671323, 11671325, 11671327] },
    // Dead Account
    // https://wheredoestheanimeleaveoff.com/where-does-the-dead-account-anime-end-in-the-manga/
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://www.animeguias.com/anime/dead-account", tvdb: &[11022510, 11522419, 11522420, 11522421, 11522422, 11522423, 11522424, 11522425, 11522426, 11522427, 11522428, 11522429] },
    // Doomed Megalopolis
    // https://centipedia.org/articles/doomed-megalopolis
    Range { year: 1991, season: 1, first: 1, kind: Canon, source: "https://en.wikipedia.org/wiki/Doomed_Megalopolis", tvdb: &[742811, 742821, 742831, 742841] },
    // Dragon Ball Super: Beerus
    // https://en.dragon-ball-official.com/news/01_4425.html
    Range { year: 2026, season: 1, first: 1, kind: AnimeCanon, source: "https://www.crunchyroll.com/series/GT00389311/", tvdb: &[11961083, 12029565, 12029669, 12029670, 12029671, 12029672, 12029673] },
    Range { year: 2026, season: 1, first: 9, kind: AnimeCanon, source: "https://www.crunchyroll.com/series/GT00389311/", tvdb: &[12091797, 12091798] },
    // Fate/Strange Fake
    // https://www.crunchyroll.com/news/latest/2026/3/28/fate-strange-fake-anime-teases-continuation-with-new-trailer-and-visual
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://animesensei.app/anime/fate-strange-fake", tvdb: &[9875671, 10880103, 11522054, 11522055, 11522056, 11522057, 11522058, 11522059, 11522060, 11522061, 11522062, 11522063, 11537307] },
    // Fool Night
    // https://www.animefillerguide.com/anime/what-chapter-does-fool-night-anime-end/
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/anime/fool-night/", tvdb: &[11858724, 12059438, 12059439, 12059440, 12059441, 12059442, 12059443, 12059444, 12059445, 12059446, 12059447, 12059448] },
    // Gungrave
    // https://anime-walker.com/gungrave/
    Range { year: 2003, season: 1, first: 1, kind: AnimeCanon, source: "https://en.wikipedia.org/wiki/List_of_Gungrave_episodes", tvdb: &[301021, 301022, 301023, 301024, 301025, 301026, 301027, 301028, 301029, 301030, 301031, 301032, 301033, 301034, 301035, 301036, 301037] },
    Range { year: 2003, season: 1, first: 18, kind: Mixed, source: "https://anime-walker.com/gungrave/", tvdb: &[301038] },
    Range { year: 2003, season: 1, first: 19, kind: AnimeCanon, source: "https://en.wikipedia.org/wiki/List_of_Gungrave_episodes", tvdb: &[301039, 301040, 301041, 301042, 301043, 301044, 301045, 301046] },
    // Guyver: The Bioboosted Armor
    // https://en.wikipedia.org/wiki/List_of_Guyver_episodes
    Range { year: 2005, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/guyver-2005/", tvdb: &[305627, 305628, 305629, 305630, 305631, 305632, 305633, 305634, 305635, 305636, 305637, 305638, 305639, 305640, 305641, 305642, 305643, 305644, 305645, 305646, 305647, 305648, 305649, 329235, 329236, 329237] },
    // House of Five Leaves
    // https://en.wikipedia.org/wiki/House_of_Five_Leaves
    Range { year: 2010, season: 1, first: 1, kind: Canon, source: "https://wheredoestheanimeleaveoff.com/where-does-the-house-of-five-leaves-anime-end-in-the-manga/", tvdb: &[2071821, 2072581, 2160271, 2160291, 2160301, 2160311, 2160331, 2160341, 2160351, 2160361, 2160461, 2418951] },
    // INVINCIBLE (2021)
    // https://en.wikipedia.org/wiki/Invincible_%28TV_series%29
    Range { year: 2021, season: 1, first: 1, kind: Canon, source: "https://www.tvmaze.com/shows/37196/invincible/episodeguide", tvdb: &[8144884, 8153158, 8153159, 8153160, 8153163, 8153164, 8153165, 8153167] },
    // https://en.wikipedia.org/wiki/Invincible_%28TV_series%29
    Range { year: 2021, season: 2, first: 1, kind: Canon, source: "https://www.tvmaze.com/shows/37196/invincible/episodeguide", tvdb: &[9911055, 9911059, 9911060, 9911061, 9911062, 9911063, 9911064, 9911065] },
    // https://en.wikipedia.org/wiki/Invincible_%28TV_series%29
    Range { year: 2021, season: 3, first: 1, kind: Canon, source: "https://www.tvmaze.com/shows/37196/invincible/episodeguide", tvdb: &[10745915, 10745944, 10745945, 10745946, 10745947, 10745948, 10745949, 10745950] },
    // https://www.aboutamazon.com/news/entertainment/invincible-season-4-prime-video
    Range { year: 2021, season: 4, first: 1, kind: Canon, source: "https://www.tvmaze.com/shows/37196/invincible/episodeguide", tvdb: &[11572709, 11572733, 11572734, 11572735, 11572736, 11572737, 11572738, 11572740] },
    // Juni Taisen: Zodiac War
    // https://en.wikipedia.org/wiki/Juni_Taisen%3A_Zodiac_War
    Range { year: 2017, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/juuni-taisen/", tvdb: &[6271258, 6271260, 6271262, 6271263, 6271264, 6271265, 6271266, 6271267, 6271269, 6271270, 6271272, 6271273] },
    // KAKEGURUI TWIN
    // https://watchordr.com/series/kakegurui/
    Range { year: 2022, season: 1, first: 1, kind: Canon, source: "https://www.netflix.com/title/81176966", tvdb: &[8831744, 9290360, 9290361, 9290362, 9290363, 9290364] },
    // Kinnikuman Perfect Origin Arc
    // https://kinnikuman.fandom.com/wiki/List_of_Kinnikuman_Episodes
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://www.animeguias.com/anime/kinnikuman-kanpeki-choujin-shiso-hen", tvdb: &[10058172, 10541124, 10541125, 10541126, 10541127, 10541128, 10541129, 10541130, 10541131, 10541132, 10579485] },
    // https://kinnikuman.fandom.com/wiki/List_of_Kinnikuman_Episodes
    Range { year: 2024, season: 2, first: 1, kind: Canon, source: "https://www.animeguias.com/anime/kinnikuman-kanpeki-choujin-shiso-hen-season-2", tvdb: &[10579486, 10904003, 10904005, 10904007, 10904009, 10904011, 10904013, 10964750, 10964752, 10964753, 10964754] },
    // Levius
    // https://www.netflix.com/title/80156799
    Range { year: 2019, season: 1, first: 1, kind: AnimeCanon, source: "https://levius.net/story", tvdb: &[7416509, 7467590, 7467592, 7467594, 7467599, 7467601, 7467603, 7467609, 7467611, 7467623, 7467624, 7467625] },
    // Liar Game
    // https://anime-tsuzuki.vercel.app/works/liar-game
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://www.liargame-anime.com/story/ep26", tvdb: &[11300466, 11721094, 11721095, 11722741, 11722742, 11722743, 11722744, 11722745, 11722746, 11722747, 11722748, 11722749, 11856829, 11856830, 11856831, 11856832, 11856833, 11856834, 11856835, 11856836, 11856837, 11856838, 11856839, 11856840, 11958258, 11958259] },
    // Lord of Mysteries
    // https://aftertheanime.com/anime/lord-of-mysteries/
    Range { year: 2025, season: 1, first: 1, kind: Canon, source: "https://en.wikipedia.org/wiki/Lord_of_Mysteries_%28animated_series%29", tvdb: &[11202458, 11214813, 11217300, 11217301, 11218185, 11218186, 11218187, 11218188, 11218189, 11218190, 11218191, 11218192, 11218193] },
    // Mao
    // https://animesensei.app/anime/mao
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://web.furinkan.com/mao/anime/tv1.html", tvdb: &[11243085, 11704283, 11704284, 11704285, 11704286, 11704287, 11704288, 11704289, 11704290, 11704291, 11704292, 11704293, 11704294, 11704295, 11704296, 11704297, 11704298, 11704299, 11704300, 11704301, 11704302, 11704303, 11704304, 11704305, 11704306, 11704307] },
    // Mission: Yozakura Family
    // https://mission-yozakura-family.fandom.com/wiki/Adaption_Chart
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/yozakura/", tvdb: &[9510437, 10335502, 10335503, 10335504, 10335505, 10335506, 10335507, 10335508, 10335509, 10335510, 10335511, 10335512, 10433860, 10433861, 10433862, 10433863, 10433864, 10433865, 10433866, 10433867, 10433868, 10433869, 10433870, 10433871, 10433872, 10433873, 10433874] },
    // https://anipath.app/en/anime/yozakura-san-chi-s2-part2/
    Range { year: 2024, season: 2, first: 1, kind: Canon, source: "https://en.wikipedia.org/wiki/Mission%3A_Yozakura_Family", tvdb: &[10732717, 11703551, 11703552, 11703553, 11703554, 11703555, 11703556, 11703557, 11703558, 11703559, 11703560, 11703561, 11868118, 12028484, 12029106, 12043772, 12043773, 12043774, 12043775, 12043776, 12043777, 12043778] },
    // NieR:Automata Ver1.1a
    // https://nier.fandom.com/wiki/NieR%3AAutomata_Ver1.1a/Episodes
    Range { year: 2023, season: 1, first: 1, kind: AnimeCanon, source: "https://nierautomata-anime.com/story/", tvdb: &[9024432, 9541726, 9541727, 9541728, 9541729, 9541730, 9541731, 9541732, 9541733, 9541734, 9541735, 9541736, 10539469, 10563981, 10563982, 10563983, 10563984, 10563985, 10563986, 10563987, 10563988, 10563989, 10563990, 10563991] },
    // NIPPON SANGOKU: The Three Nations of the Crimson Sun
    // https://animesensei.app/anime/nippon-sangoku
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://www.animefillerguide.com/what-chapter-does-nippon-sangoku-anime-end/", tvdb: &[11580609, 11703514, 11703515, 11703516, 11703517, 11703518, 11703519, 11703520, 11703521, 11703522, 11703523, 11703524] },
    // Overgeared
    // https://www.crunchyroll.com/watch/GE00384238TEIN/cursed-pope
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/tempal-item-no-chikara/", tvdb: &[11823655, 12004882, 12004883, 12015280, 12015281, 12015282, 12015283, 12015284, 12015285] },
    // Phantom: Requiem for the Phantom
    // https://en.wikipedia.org/wiki/List_of_Phantom%3A_Requiem_for_the_Phantom_episodes
    Range { year: 2009, season: 1, first: 1, kind: AnimeCanon, source: "https://fillercharts.com/anime/phantom-requiem/", tvdb: &[503491, 503771, 538401, 538411, 538421, 538431, 628451, 693081, 693091, 693101] },
    Range { year: 2009, season: 1, first: 12, kind: AnimeCanon, source: "https://fillercharts.com/anime/phantom-requiem/", tvdb: &[764161, 764171, 764181, 764191, 886431, 886441, 958811] },
    Range { year: 2009, season: 1, first: 20, kind: AnimeCanon, source: "https://fillercharts.com/anime/phantom-requiem/", tvdb: &[1012941, 1012951, 1012961, 1012971, 1012981, 1127631, 1127641] },
    // Sentenced to Be a Hero
    // https://wheredoestheanimeleaveoff.com/where-does-the-sentenced-to-be-a-hero-anime-end-in-the-light-novel/
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://animesensei.app/anime/sentenced-to-be-a-hero", tvdb: &[10116028, 11506126, 11518445, 11518446, 11518447, 11518448, 11518449, 11518450, 11518451, 11518452, 11518453, 11518454] },
    // Shigurui: Death Frenzy
    // https://horrormangaguide.com/shigurui-manga-review/
    Range { year: 2007, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/shigurui/", tvdb: &[979481, 979491, 979501, 979511, 979521, 979531, 979541, 979551, 979561, 979571, 979581, 979591] },
    // Skeleton Knight in Another World
    // https://www.animegeek.com/skeleton-knight-in-another-world-season-2-release-date-gaikotsu-kishi-sama-tadaima-isekai-e-odekakechuu-season-2/
    Range { year: 2022, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/gaikotsu-kishi-sama/", tvdb: &[8407070, 9075220, 9075221, 9075222, 9075223, 9075224, 9075225, 9075226, 9075227, 9075228, 9075229, 9075230] },
    // https://animecorner.me/db/anime/skeleton-knight-in-another-world-ii
    Range { year: 2022, season: 2, first: 1, kind: Canon, source: "https://fillercharts.com/anime/gaikotsu-kishi-sama-ii/", tvdb: &[10854068, 11836295, 11836296, 11836297, 11876802, 11876803, 11876804, 11876805, 11876806, 11876807, 11876808, 11876809] },
    // Sword of the Demon Hunter
    // https://yomoru.com/series/sword-of-the-demon-hunter-kijin-gentosho/
    Range { year: 2025, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/kijin-gentoushou/", tvdb: &[10157618, 11048908, 11048909, 11048910, 11048911, 11048912, 11048913, 11048914, 11048915, 11048916, 11048917, 11048918, 11048919, 11048920, 11048921, 11048922, 11048923, 11048924, 11048925, 11048926, 11048927, 11048928, 11048929, 11058217] },
    // The Daily Life of the Immortal King
    // https://fillercharts.com/anime/xian-wang-de-richang-shenghuo/
    Range { year: 2020, season: 1, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/46240/the-daily-life-of-the-immortal-king/episodeguide", tvdb: &[7580583, 7580585, 7580586, 7580587, 7580588, 7580589, 7580590, 7580591, 7587775, 7587776, 7587778, 7587780, 7587783, 7587784, 7587785] },
    // https://bingesenpai.com/watch-order/the-daily-life-of-the-immortal-king
    Range { year: 2020, season: 2, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/46240/the-daily-life-of-the-immortal-king/episodeguide", tvdb: &[8590061, 8809972, 8810043, 8810044, 8810045, 8810046, 8810047, 8810048, 8810049, 8810051, 8810052, 8810053] },
    // https://bingesenpai.com/watch-order/the-daily-life-of-the-immortal-king
    Range { year: 2020, season: 3, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/46240/the-daily-life-of-the-immortal-king/episodeguide", tvdb: &[9373653, 9377493, 9391315, 9402487, 9404162, 9404164, 9404165, 9404166, 9404167, 9404168, 9404169, 9404170] },
    // https://bingesenpai.com/watch-order/the-daily-life-of-the-immortal-king
    Range { year: 2020, season: 4, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/46240/the-daily-life-of-the-immortal-king/episodeguide", tvdb: &[10196503, 10197578, 10198072, 10198074, 10198076, 10198078, 10198080, 10198082, 10198084, 10198086, 10198088, 10198090] },
    // https://bingesenpai.com/watch-order/the-daily-life-of-the-immortal-king
    Range { year: 2020, season: 5, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/46240/the-daily-life-of-the-immortal-king/episodeguide", tvdb: &[11440604, 11507767, 11507787, 11507789, 11507790, 11507791, 11507792, 11507793, 11507794, 11507795, 11507796, 11507797] },
    // The Darwin Incident
    // https://theanimelist.net/anime/darwin-jihen
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://animesensei.app/anime/the-darwin-incident", tvdb: &[10506046, 11526206, 11526207, 11526208, 11526209, 11526210, 11526211, 11526212, 11526213, 11526214, 11526215, 11526216, 11526217] },
    // THE GHOST IN THE SHELL
    // https://wheredoestheanimeleaveoff.com/where-does-the-ghost-in-the-shell-anime-end-in-the-manga/
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://www.theghostintheshell-anime.jp/en/story/", tvdb: &[10511679, 11874725, 11874726, 11874727, 11874728, 11874729, 11874730, 11874731, 11874732, 11874733] },
    // The Guyver: Bio-Booster Armor
    // https://www.anime.digital/anime/the-guyver-bio-booster-armor-ova-1989
    Range { year: 1989, season: 1, first: 1, kind: AnimeCanon, source: "https://en.wikipedia.org/wiki/The_Guyver%3A_Bio-Booster_Armor", tvdb: &[305615, 305616, 305617, 305618, 305619, 305620, 305621, 305622, 305623, 305624, 305625, 305626] },
    // The Legend of Vox Machina
    // https://thetvdb.com/series/the-legend-of-vox-machina
    Range { year: 2022, season: 1, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/44885/the-legend-of-vox-machina/episodeguide", tvdb: &[8304748, 8937082, 8937083, 8937084, 8937086, 8937087, 8937088, 8937089, 8937090, 8937091, 8937092, 8937093] },
    // https://thetvdb.com/series/the-legend-of-vox-machina
    Range { year: 2022, season: 2, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/44885/the-legend-of-vox-machina/episodeguide", tvdb: &[9396390, 9396391, 9399742, 9399744, 9399745, 9399746, 9399747, 9399748, 9399749, 9399750, 9399751, 9399752] },
    // https://thetvdb.com/series/the-legend-of-vox-machina
    Range { year: 2022, season: 3, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/44885/the-legend-of-vox-machina/episodeguide", tvdb: &[10533597, 10657828, 10657829, 10657830, 10657831, 10657832, 10657833, 10657834, 10657835, 10657836, 10657837, 10657838] },
    // https://criticalrole.fandom.com/wiki/The_Legend_of_Vox_Machina%2C_Season_Four
    Range { year: 2022, season: 4, first: 1, kind: AnimeCanon, source: "https://www.tvmaze.com/shows/44885/the-legend-of-vox-machina/episodeguide", tvdb: &[11670524, 11816231, 11816232, 11816233, 11816234, 11816235, 11816236, 11816237, 11816238, 11816239, 11816240, 11816241] },
    // The Mighty Nein
    // https://www.rottentomatoes.com/tv/the_mighty_nein/s01
    Range { year: 2025, season: 1, first: 1, kind: AnimeCanon, source: "https://www.aboutamazon.com/news/entertainment/the-mighty-nein-prime-video", tvdb: &[9581353, 11370987, 11370988, 11370989, 11370990, 11370991, 11370992, 11370993] },
    // The Unwanted Undead Adventurer
    // https://yomoru.com/series/the-unwanted-undead-adventurer/
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/unwanted-undead-adventurer/", tvdb: &[10001057, 10191670, 10191671, 10191672, 10191673, 10191674, 10191675, 10191676, 10191677, 10191678, 10191679, 10191680] },
    // The Water Magician
    // https://yomoru.com/series/the-water-magician/
    Range { year: 2025, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/mizu-zokusei-no-mahoutsukai/", tvdb: &[10899774, 11225996, 11225997, 11225998, 11225999, 11226000, 11227016, 11227017, 11227018, 11227019, 11227020, 11227021] },
    // The Wrong Way to Use Healing Magic
    // https://wheredoestheanimeleaveoff.com/where-does-the-wrong-way-to-use-healing-magic-anime-end-in-the-light-novel/
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/wrong-way-to-use-healing-magic/", tvdb: &[9794262, 10193949, 10193950, 10193951, 10193952, 10193953, 10193954, 10193955, 10193956, 10193957, 10193958, 10193959, 10231129] },
    // Tomb Raider King
    // https://www.chapterbrief.net/blog/tomb-raider-king-manhwa-vs-anime
    Range { year: 2026, season: 1, first: 1, kind: Canon, source: "https://animesensei.app/anime/tomb-raider-king", tvdb: &[10583409, 11845790, 11877437, 11877438, 11877439, 11877440, 11877441, 11877442, 11877443, 11877444, 11877445, 11877446] },
    // Trigun Stampede
    // https://trigun-anime.com/stampede/
    Range { year: 2023, season: 1, first: 1, kind: AnimeCanon, source: "https://trigun-anime.com/stampede/episodes/", tvdb: &[9223681, 9546123, 9546252, 9546253, 9546254, 9546255, 9546256, 9546257, 9546258, 9546259, 9546260] },
    // https://www.crunchyroll.com/watch/G4VUWQNPJ/quo-vadis
    Range { year: 2023, season: 2, first: 1, kind: AnimeCanon, source: "https://trigun-anime.com/episodes/", tvdb: &[11194455, 11522035, 11522036, 11522037, 11522038, 11522039, 11522040, 11522041, 11522042, 11522043, 11522044, 11522045] },
    // Uzumaki
    // https://anipath.app/en/manga/uzumaki-manga/
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://www.adultswim.com/videos/uzumaki", tvdb: &[7341873, 7341874, 7341875, 7341876] },
    // Wistoria: Wand and Sword
    // https://animesensei.app/anime/wistoria-wand-and-sword
    Range { year: 2024, season: 1, first: 1, kind: Canon, source: "https://fillercharts.com/anime/wistoria/", tvdb: &[10299050, 10531686, 10531687, 10531688, 10531689, 10531690, 10532202, 10532203, 10532204, 10532205, 10532206, 10532207] },
    // https://animesensei.app/anime/wistoria-wand-and-sword
    Range { year: 2024, season: 2, first: 1, kind: Canon, source: "https://fillercharts.com/anime/wistoria-s2/", tvdb: &[10720711, 11703642, 11703643, 11703644, 11703645, 11703646, 11703647, 11703648, 11703649, 11703650, 11703651, 11703652] },
];
