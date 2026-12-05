use bytes::{Buf, BufMut, Bytes, BytesMut};
use crab_nbt::error::Error;
use crab_nbt::nbt::compound::NbtCompound;
use crab_nbt::nbt::utils::*;
use derive_more::From;
use std::fmt::{self, Debug, Display, Formatter};
use std::cmp::Ordering;
use std::io::Cursor;

use crate::nbt::error::SnbtDeserialisationError;
use crate::nbt::snbt::de::numbers::{may_start_number, read_number_or_numboid_const, NumberType};
use crate::nbt::snbt::de::utils::{
    consume_whitespace, expect_char, expect_str, expect_str_ignore_case,
    impl_FromStr_through_FromVisitor, read_quoted_string, read_string, FromVisitor, StrVisitor,
};

use crate::nbt::list::NbtList;
use crate::nbt::nbt_trait::{NbtCompatible, PrivateNbtCompatible};

macro_rules! call_uniform {
    (($self:ident$(.$($expression:tt)+)?), $end_case:expr) => {
        {
            use self::NbtTag::*;
            match $self {
                End => $end_case,
                Byte(x) => x$(.$($expression)*)?,
                Short(x) => x$(.$($expression)*)?,
                Int(x) => x$(.$($expression)*)?,
                Long(x) => x$(.$($expression)*)?,
                Float(x) => x$(.$($expression)*)?,
                Double(x) => x$(.$($expression)*)?,
                ByteArray(x) => x$(.$($expression)*)?,
                String(x) => x$(.$($expression)*)?,
                List(x) => x$(.$($expression)*)?,
                Compound(x) => x$(.$($expression)*)?,
                IntArray(x) => x$(.$($expression)*)?,
                LongArray(x) => x$(.$($expression)*)?,
            }
        }
    };
}

/// Enum representing the different types of NBT tags.
/// Each variant corresponds to a different type of data that can be stored in an NBT tag.
#[repr(u8)]
#[derive(Clone, Debug, From)]
pub enum NbtTag {
    End = END_ID,
    Byte(i8) = BYTE_ID,
    Short(i16) = SHORT_ID,
    Int(i32) = INT_ID,
    Long(i64) = LONG_ID,
    Float(f32) = FLOAT_ID,
    Double(f64) = DOUBLE_ID,
    ByteArray(Bytes) = BYTE_ARRAY_ID,
    String(String) = STRING_ID,
    List(NbtList) = LIST_ID,
    Compound(NbtCompound) = COMPOUND_ID,
    IntArray(Vec<i32>) = INT_ARRAY_ID,
    LongArray(Vec<i64>) = LONG_ARRAY_ID,
}

impl PartialEq for NbtTag {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Byte(a), Self::Byte(b)) => a == b,
            (Self::Short(a), Self::Short(b)) => a == b,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Long(a), Self::Long(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => a.total_cmp(b) == Ordering::Equal,
            (Self::Double(a), Self::Double(b)) => a.total_cmp(b) == Ordering::Equal,
            (Self::ByteArray(a), Self::ByteArray(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            (Self::List(a), Self::List(b)) => a == b,
            (Self::Compound(a), Self::Compound(b)) => a == b,
            (Self::IntArray(a), Self::IntArray(b)) => a == b,
            (Self::LongArray(a), Self::LongArray(b)) => a == b,
            _ => self.get_type_id() == other.get_type_id(),
        }
    }
}

impl Eq for NbtTag {}

impl PartialOrd for NbtTag {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NbtTag {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Byte(a), Self::Byte(b)) => a.cmp(b),
            (Self::Short(a), Self::Short(b)) => a.cmp(b),
            (Self::Int(a), Self::Int(b)) => a.cmp(b),
            (Self::Long(a), Self::Long(b)) => a.cmp(b),
            (Self::Float(a), Self::Float(b)) => a.total_cmp(b),
            (Self::Double(a), Self::Double(b)) => a.total_cmp(b),
            (Self::ByteArray(a), Self::ByteArray(b)) => a.cmp(b),
            (Self::String(a), Self::String(b)) => a.cmp(b),
            (Self::List(a), Self::List(b)) => a.cmp(b),
            (Self::Compound(a), Self::Compound(b)) => a.cmp(b),
            (Self::IntArray(a), Self::IntArray(b)) => a.cmp(b),
            (Self::LongArray(a), Self::LongArray(b)) => a.cmp(b),
            _ => self.get_type_id().cmp(&other.get_type_id()),
        }
    }
}

impl NbtTag {
    /// Returns the numeric id associated with the data type.
    pub const fn get_type_id(&self) -> u8 {
        // See https://doc.rust-lang.org/reference/items/enumerations.html#pointer-casting
        unsafe { *(self as *const Self as *const u8) }
    }

    pub fn serialize(&self) -> Bytes {
        let mut bytes = BytesMut::new();
        self.serialize_into(&mut bytes);
        bytes.freeze()
    }

    pub fn serialize_into(&self, bytes: &mut BytesMut) {
        bytes.put_u8(self.get_type_id());
        self.serialize_data_into(bytes);
    }

    pub fn serialize_data(&self) -> Bytes {
        let mut bytes = BytesMut::new();
        self.serialize_data_into(&mut bytes);
        bytes.freeze()
    }

    pub fn serialize_data_into(&self, bytes: &mut impl BufMut) {
        call_uniform!(
            (self.serialize_content_into(bytes)),
            () // End has no data, so serialization is noop
        );
    }

    pub fn deserialize(bytes: &mut impl Buf) -> Result<NbtTag, Error> {
        let tag_id = bytes.try_get_u8()?;
        Self::deserialize_data(bytes, tag_id)
    }

    pub fn deserialize_from_cursor(cursor: &mut Cursor<&[u8]>) -> Result<NbtTag, Error> {
        Self::deserialize(cursor)
    }

    pub fn deserialize_data(bytes: &mut impl Buf, tag_id: u8) -> Result<NbtTag, Error> {
        macro_rules! gen_match {
            (
                {
                    target = $target:expr,
                    bytes = $bytes:expr,
                    end = $end:expr,
                    else = $else:expr
                },
                $($tag_id:ident => $converter:expr),*
            ) => {
                {
                    fn deser_helper<T: PrivateNbtCompatible>(bytes: &mut impl Buf) -> Result<T, Error> {
                        T::deserialize_data(bytes)
                    }
                    match $target {
                        END_ID => $end,
                        $($tag_id => deser_helper($bytes).map($converter)),*,
                        _ => $else
                    }
                }
            };
        }
        gen_match!(
            {
                target = tag_id,
                bytes = bytes,
                end = Ok(NbtTag::End),
                else = Err(Error::UnknownTagId(tag_id))
            },
            BYTE_ID => NbtTag::Byte,
            SHORT_ID => NbtTag::Short,
            INT_ID => NbtTag::Int,
            LONG_ID => NbtTag::Long,
            FLOAT_ID => NbtTag::Float,
            DOUBLE_ID => NbtTag::Double,
            BYTE_ARRAY_ID => NbtTag::ByteArray,
            STRING_ID => NbtTag::String,
            LIST_ID => NbtTag::List,
            COMPOUND_ID => NbtTag::Compound,
            INT_ARRAY_ID => NbtTag::IntArray,
            LONG_ARRAY_ID => NbtTag::LongArray
        )
    }

    pub fn deserialize_data_from_cursor(
        cursor: &mut Cursor<&[u8]>,
        tag_id: u8,
    ) -> Result<NbtTag, Error> {
        Self::deserialize_data(cursor, tag_id)
    }

    pub fn extract_byte(&self) -> Option<i8> {
        match self {
            NbtTag::Byte(byte) => Some(*byte),
            _ => None,
        }
    }

    pub fn extract_short(&self) -> Option<i16> {
        match self {
            NbtTag::Short(short) => Some(*short),
            _ => None,
        }
    }

    pub fn extract_int(&self) -> Option<i32> {
        match self {
            NbtTag::Int(int) => Some(*int),
            _ => None,
        }
    }

    pub fn extract_long(&self) -> Option<i64> {
        match self {
            NbtTag::Long(long) => Some(*long),
            _ => None,
        }
    }

    pub fn extract_float(&self) -> Option<f32> {
        match self {
            NbtTag::Float(float) => Some(*float),
            _ => None,
        }
    }

    pub fn extract_double(&self) -> Option<f64> {
        match self {
            NbtTag::Double(double) => Some(*double),
            _ => None,
        }
    }

    pub fn extract_bool(&self) -> Option<bool> {
        match self {
            NbtTag::Byte(byte) => Some(*byte != 0),
            _ => None,
        }
    }

    pub fn extract_byte_array(&self) -> Option<Bytes> {
        match self {
            // Note: Bytes are free to clone, so we can hand out an owned type
            NbtTag::ByteArray(byte_array) => Some(byte_array.clone()),
            _ => None,
        }
    }

    pub fn extract_string(&self) -> Option<&String> {
        match self {
            NbtTag::String(string) => Some(string),
            _ => None,
        }
    }

    pub fn extract_list(&self) -> Option<&NbtList> {
        match self {
            NbtTag::List(list) => Some(list),
            _ => None,
        }
    }

    pub fn extract_compound(&self) -> Option<&NbtCompound> {
        match self {
            NbtTag::Compound(compound) => Some(compound),
            _ => None,
        }
    }

    pub fn extract_int_array(&self) -> Option<&Vec<i32>> {
        match self {
            NbtTag::IntArray(int_array) => Some(int_array),
            _ => None,
        }
    }

    pub fn extract_long_array(&self) -> Option<&Vec<i64>> {
        match self {
            NbtTag::LongArray(long_array) => Some(long_array),
            _ => None,
        }
    }

    pub(crate) fn is_truthy(&self) -> bool {
        use self::NbtTag::*;
        match self {
            End => false,
            &Byte(x) => x != 0,
            &Short(x) => x != 0,
            &Int(x) => x != 0,
            &Long(x) => x != 0,
            &Float(x) => x <= -1.0 || x >= 1.0,
            &Double(x) => x <= -1.0 || x >= 1.0,
            ByteArray(x) => !x.is_empty(),
            IntArray(x) => !x.is_empty(),
            LongArray(x) => !x.is_empty(),
            String(x) => !x.is_empty(),
            List(x) => !x.is_empty(),
            Compound(x) => !x.child_tags.is_empty(),
        }
    }

    /// Returns a [Some] with a reference to a dyn [NbtCompatible],
    /// if this tag is not [NbtTag::End], else [None].
    ///
    /// See also: [NbtTag::as_nbt_compatible_mut]
    pub fn as_nbt_compatible(&self) -> Option<&dyn NbtCompatible> {
        Some(call_uniform!((self), return None))
    }

    /// Returns a [Some] with a mutable reference to a dyn [NbtCompatible],
    /// if this tag is not [NbtTag::End], else [None].
    ///
    /// See also: [NbtTag::as_nbt_compatible]
    pub fn as_nbt_compatible_mut(&mut self) -> Option<&mut dyn NbtCompatible> {
        Some(call_uniform!((self), return None))
    }

    pub(crate) fn wrap(self) -> NbtCompound {
        NbtCompound { child_tags: vec![(String::new(), self)] }
    }
}

impl From<&str> for NbtTag {
    fn from(value: &str) -> Self {
        NbtTag::String(value.to_string())
    }
}

impl From<&[u8]> for NbtTag {
    fn from(value: &[u8]) -> Self {
        NbtTag::ByteArray(Bytes::copy_from_slice(value))
    }
}

impl From<bool> for NbtTag {
    fn from(value: bool) -> Self {
        NbtTag::Byte(value as i8)
    }
}

impl Display for NbtTag {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        call_uniform!((self.write_snbt(f)), Ok(()))
    }
}

impl FromVisitor for NbtTag {
    type Err = SnbtDeserialisationError;

    fn from_visitor(visitor: &mut StrVisitor) -> Result<Self, Self::Err> {
        const TRUE: NbtTag = NbtTag::Byte(1);
        const FALSE: NbtTag = NbtTag::Byte(0);

        match visitor
            .peek()
            .ok_or_else(|| SnbtDeserialisationError::from_visitor(visitor, "any SNBT character"))?
        {
            '{' => NbtCompound::from_visitor(visitor).map(NbtTag::Compound),
            '[' => {
                _ = visitor.next();
                consume_whitespace(visitor);
                if visitor.next_if(|c| c == ']').is_some() {
                    Ok(NbtTag::List(NbtList::default()))
                } else if visitor.peek_nth(1).filter(|c| *c == ';').is_some() {
                    // we know visitor.nth(1) will be Some and StrVisitor is fused
                    // => visitor.next must be Some
                    match visitor.next().unwrap() {
                        'I' => read_snbt_array::<i32>(visitor).map(NbtTag::IntArray),
                        'B' => read_snbt_array::<i8>(visitor).map(|arr| {
                            NbtTag::ByteArray(arr.into_iter().map(|b| b as u8).collect())
                        }),
                        'L' => read_snbt_array::<i64>(visitor).map(NbtTag::LongArray),
                        _ => Err(SnbtDeserialisationError::from_visitor(
                            visitor,
                            "an array type identifier",
                        )),
                    }
                } else {
                    // NOTE: This branch also triggers if visitor is fully consumed
                    read_list(visitor).map(NbtTag::List)
                }
            }
            c if may_start_number(c) => read_number_or_numboid_const(visitor),
            _ => {
                if expect_str_ignore_case(visitor, "true").is_ok() {
                    Ok(TRUE)
                } else if expect_str_ignore_case(visitor, "false").is_ok() {
                    Ok(FALSE)
                } else if expect_str(visitor, "bool(").is_ok() {
                    consume_whitespace(visitor);

                    let tag = if visitor.peek().is_some() {
                        read_number_or_numboid_const(visitor)?.is_truthy().into()
                    } else {
                        return Err(SnbtDeserialisationError::from_visitor(visitor, "EOF"));
                    };
                    consume_whitespace(visitor);
                    expect_char(visitor, ')', ")")?;
                    Ok(tag)
                } else if expect_str(visitor, "uuid(").is_ok() {
                    consume_whitespace(visitor);
                    let tag = uuid_from_str(&read_quoted_string(visitor)?)
                        .map(Vec::from)
                        .map(NbtTag::IntArray);

                    consume_whitespace(visitor);
                    expect_char(visitor, ')', ")")?;
                    tag
                } else {
                    read_string(visitor).map(NbtTag::String)
                }
            }
        }
    }
}
impl_FromStr_through_FromVisitor!(NbtTag);

fn write_listlike<T: Display, I: IntoIterator<Item = T>>(
    f: &mut Formatter<'_>,
    prefix: &'static str,
    affix: &'static str,
    arr: I,
) -> fmt::Result {
    write!(f, "[{prefix}")?;
    join_formatted(
        f,
        ", ",
        arr.into_iter()
            .map(|x| move |f: &mut Formatter<'_>| write!(f, "{x}{affix}")),
    )?;
    write!(f, "]")
}

fn uuid_from_str(name: &str) -> Result<[i32; 4], SnbtDeserialisationError> {
    // 32 hex digits + 4 dashes
    let len = name.len();
    if len > 36 {
        return Err(SnbtDeserialisationError::UuidStringTooBig);
    }

    let mut dashes = name
        .chars()
        .enumerate()
        .filter(|(_, c)| *c == '-')
        .map(|(i, _)| i);

    let Some(dash_1) = dashes.next() else {
        return Err(SnbtDeserialisationError::UuidNotEnoughDashes(0));
    };
    let Some(dash_2) = dashes.next() else {
        return Err(SnbtDeserialisationError::UuidNotEnoughDashes(1));
    };
    let Some(dash_3) = dashes.next() else {
        return Err(SnbtDeserialisationError::UuidNotEnoughDashes(2));
    };
    let Some(dash_4) = dashes.next() else {
        return Err(SnbtDeserialisationError::UuidNotEnoughDashes(3));
    };

    if dashes.next().is_some() {
        return Err(SnbtDeserialisationError::UuidStringTooBig);
    }

    let mut msb = u64::from_str_radix(&name[..dash_1], 16)? & 0xFFFF_FFFF;
    msb <<= 16;
    msb |= u64::from_str_radix(&name[dash_1 + 1..dash_2], 16)? & 0xFFFF;
    msb <<= 16;
    msb |= u64::from_str_radix(&name[dash_2 + 1..dash_3], 16)? & 0xFFFF;

    let mut lsb = u64::from_str_radix(&name[dash_3 + 1..dash_4], 16)? & 0xFFFF;
    lsb <<= 48;
    lsb |= u64::from_str_radix(&name[dash_4 + 1..], 16)? & 0xFFFF_FFFF_FFFF;

    let &[a, b] = msb.to_be_bytes().as_chunks::<4>().0 else {
        unreachable!()
    };
    let &[c, d] = lsb.to_be_bytes().as_chunks::<4>().0 else {
        unreachable!()
    };

    Ok([a, b, c, d].map(i32::from_be_bytes))
}

const LIST_SEPARATOR_MSG: &str = ", or ]";
/// Reads an SNBT List with correction for heterogeneous lists.
/// Assumes the opening `[` character has already been consumed.
fn read_list(visitor: &mut StrVisitor) -> Result<NbtList, SnbtDeserialisationError> {
    let mut content = NbtList::default();
    // TODO: This should be improved to remove the unreachable and ideally this variable.
    let mut content_is_wrapped = false;
    loop {
        consume_whitespace(visitor);
        let tag = NbtTag::from_visitor(visitor)?;
        
        if !content_is_wrapped {
            if let Err(tag) = content.try_push(tag) {
                content_is_wrapped = true;
                content.ensure_wrapped().push(tag.wrap());
            }
        } else {
            match &mut content {
                NbtList::Compound(arr) => arr.push(tag.wrap()),
                _ => unreachable!()
            }
        }

        consume_whitespace(visitor);

        match visitor
            .next_if(|c| c == ',' || c == ']')
            .ok_or_else(|| SnbtDeserialisationError::from_visitor(visitor, LIST_SEPARATOR_MSG))?
        {
            ']' => break,
            ',' => {
                consume_whitespace(visitor);
                if visitor.next_if(|c| c == ']').is_some() {
                    break;
                }
            }
            _ => (),
        }
    }
    content.shrink_to_fit();
    Ok(content)
}

fn read_snbt_array<Number>(
    visitor: &mut StrVisitor,
) -> Result<Vec<Number>, SnbtDeserialisationError>
where
    Number: PrimitiveNumber + From<i8> + TryFrom<i16> + TryFrom<i32> + TryFrom<i64>,
    SnbtDeserialisationError: From<<Number as TryFrom<i16>>::Error>
        + From<<Number as TryFrom<i32>>::Error>
        + From<<Number as TryFrom<i64>>::Error>,
{
    consume_whitespace(visitor);
    // This was missing once. It took me days to find that bug!
    expect_char(visitor, ';', ";")?;
    let mut content: Vec<Number> = vec![];
    loop {
        consume_whitespace(visitor);
        if visitor.peek() != Some(']') {
            let num = crate::nbt::snbt::de::numbers::read_number(
                visitor,
                Some(Number::number_type()),
                None,
            )?;

            // Only allow number that have an equal or smaller width than the type of the array
            match num {
                // Byte is the smallest number, so conversion to a larger one always succeeds
                NbtTag::Byte(num) => content.push(num.into()),
                NbtTag::Short(num) => {
                    // Only accept Short if the width type of the array is equal or larger than the width of a Short,
                    // otherwise, return an error to say we are only expecting smaller numbers
                    if Number::bits() >= i16::BITS {
                        content.push(num.try_into()?)
                    } else {
                        return Err(SnbtDeserialisationError::from_visitor(visitor, "byte"));
                    }
                }
                NbtTag::Int(num) => {
                    // Only accept Int if the width type of the array is equal or larger than the width of an Int,
                    // otherwise, return an error to say we are only expecting smaller numbers
                    if Number::bits() >= i32::BITS {
                        content.push(num.try_into()?)
                    } else {
                        return Err(SnbtDeserialisationError::from_visitor(
                            visitor,
                            "short or byte",
                        ));
                    }
                }
                NbtTag::Long(num) => {
                    // Only accept Long if the width type of the array is equal or larger than the width of a Long,
                    // otherwise, return an error to say we are only expecting smaller numbers
                    if Number::bits() >= i64::BITS {
                        content.push(num.try_into()?)
                    } else {
                        return Err(SnbtDeserialisationError::from_visitor(
                            visitor,
                            "int, short, or byte",
                        ));
                    }
                }
                _ => return Err(SnbtDeserialisationError::from_visitor(visitor, "number")),
            }
        }

        consume_whitespace(visitor);
        match visitor
            .next_if(|c| c == ',' || c == ']')
            .ok_or_else(|| SnbtDeserialisationError::from_visitor(visitor, LIST_SEPARATOR_MSG))?
        {
            ']' => break,
            ',' => {
                consume_whitespace(visitor);
                if visitor.next_if(|c| c == ']').is_some() {
                    break;
                }
            }
            _ => (),
        }
    }
    Ok(content)
}

trait PrimitiveNumber: Sized {
    fn bits() -> u32;
    fn number_type() -> NumberType;
}

impl PrimitiveNumber for i8 {
    fn bits() -> u32 {
        Self::BITS
    }

    fn number_type() -> NumberType {
        NumberType::Byte
    }
}

impl PrimitiveNumber for i16 {
    fn bits() -> u32 {
        Self::BITS
    }

    fn number_type() -> NumberType {
        NumberType::Short
    }
}

impl PrimitiveNumber for i32 {
    fn bits() -> u32 {
        Self::BITS
    }

    fn number_type() -> NumberType {
        NumberType::Integer
    }
}

impl PrimitiveNumber for i64 {
    fn bits() -> u32 {
        Self::BITS
    }

    fn number_type() -> NumberType {
        NumberType::Long
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        nbt::{snbt::de::utils::StrVisitor, tag::read_number_or_numboid_const},
        NbtTag,
    };

    fn number_helper(s: &str) -> NbtTag {
        read_number_or_numboid_const(&mut StrVisitor::new(s)).unwrap()
    }

    #[test]
    fn test_numbers() {
        assert_eq!(number_helper("1.5"), NbtTag::Double(1.5));
    }
}
