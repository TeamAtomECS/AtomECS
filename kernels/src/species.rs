//! Laser cooling transitions of common species.

use crate::constant::BOHRMAG;
use crate::transition;

transition!(Strontium88_461, 650_759_219_088_937.0, 32e6, 430.0, BOHRMAG, -BOHRMAG, 0.0);

transition!(Rubidium87_780D2, 384_228_115_202_521.0, 6.065e6, 16.69, BOHRMAG, -BOHRMAG, 0.0); //[Steck, 87 D2]

transition!(
    Strontium88_689,
    434_829_121_311_000.0, // [G. Ferrari et. al. (2003)](doi:10.1142/9789814590174_0001)
    7.4e3, // [Stellmer, Schreck, Killian (2014)](doi:10.1142/9789814590174_0001)
    0.0295, // [Stellmer, Schreck, Killian (2014)](doi:10.1142/9789814590174_0001)
    BOHRMAG,
    -BOHRMAG,
    0.0
);
